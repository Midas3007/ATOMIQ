mod coingecko;
mod config;
mod dashboard;
mod dex;
mod discovery;
mod executor;
mod jupiter;
mod live;
mod market_hours;
mod output;
mod registry;
mod rpc;
mod spread;
mod venue;
mod ws;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand, ValueEnum};
use coingecko::CoinGecko;
use config::Config;
use discovery::Discovery;
use registry::{Registry, Role};
use rpc::Rpc;
use spread::Source;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Parser)]
#[command(
    name = "longtail",
    about = "Long-tail Solana spread scanner (tokenized stocks, FX stables, alts)"
)]
struct Cli {
    #[arg(short, long, default_value = "config.toml", global = true)]
    config: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, ValueEnum)]
enum Feed {
    /// getMultipleAccounts every `rpc.poll_ms` — works on any RPC, ~1 req per 100 pools per tick
    Poll,
    /// accountSubscribe push updates — lowest latency, needs a websocket-capable RPC
    Ws,
}

#[derive(Subcommand)]
enum Cmd {
    /// Resolve the universe via CoinGecko and list every tracked pool
    Discover,
    /// One-shot: discovery + a single on-chain snapshot, prints CoinGecko vs live spreads,
    /// then checks actionable signals with real Jupiter round-trip quotes
    Scan {
        /// Also Jupiter-verify the N best live signals even if below threshold
        #[arg(long, default_value_t = 0)]
        verify_top: usize,
    },
    /// Jupiter round-trip USDC -> token -> USDC at a few sizes (manual check)
    Roundtrip {
        mint: String,
        #[arg(long, value_delimiter = ',')]
        sizes: Option<Vec<f64>>,
    },
    /// Continuous live scanning; actionable spreads go to the JSONL file
    Watch {
        #[arg(long, value_enum, default_value_t = Feed::Poll)]
        feed: Feed,
        /// Address for the web dashboard
        #[arg(long, default_value = "127.0.0.1:8787")]
        dashboard: String,
        #[arg(long)]
        no_dashboard: bool,
        /// Send real trades through Jito (also needs `[live] enabled = true` and the keypair
        /// file named by `ATOMIQ_KEYPAIR`). Every bundle carries the on-chain profit guard.
        #[arg(long)]
        live: bool,
    },
    /// Pre-flight for live trading: keypair, balances, Jito, settings, and an optional
    /// guarded dry run on a token. Signs and sends nothing.
    LiveCheck { mint: Option<String> },
    /// Build the full flash-loan transaction for USDC -> token -> USDC and simulate it on mainnet
    Simulate {
        mint: String,
        #[arg(long, default_value_t = 100.0)]
        size: f64,
        /// Test mode: simulate as an account that already holds USDC, so even a losing
        /// round trip can repay and the full success path (repay + tip) is exercised
        #[arg(long)]
        with_usdc_buffer: bool,
        /// Name to show on the dashboard (defaults to the shortened mint)
        #[arg(long)]
        symbol: Option<String>,
        /// Add the on-chain profit guard: the transaction fails unless the round trip
        /// returns at least this much USDC profit (negative values are for testing)
        #[arg(long, allow_hyphen_values = true)]
        min_profit: Option<f64>,
    },
    /// Decode one pool account and print what the scanner sees (sanity-check offsets)
    VerifyPool { address: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,longtail_scanner=info".into()),
        )
        .with_target(false)
        .init();

    load_dotenv();
    let cli = Cli::parse();
    let cfg = Config::load(&cli.config)?;
    let rpc = Rpc::new(&cfg.rpc.http_url)?;

    match cli.cmd {
        Cmd::VerifyPool { address } => verify_pool(&rpc, &address).await,
        Cmd::Discover => {
            let reg = Registry::default();
            let cg = CoinGecko::new(&cfg.coingecko)?;
            Discovery::new(&cfg, &cg, &reg).refresh().await?;
            reg.resolve_onchain(&rpc).await?;
            print_pools(&reg);
            Ok(())
        }
        Cmd::Simulate {
            mint,
            size,
            with_usdc_buffer,
            symbol,
            min_profit,
        } => {
            let jup = jupiter::Jupiter::new(&cfg.execution)?;
            let ex = executor::Executor::new(&cfg.execution, &rpc, &jup).await?;
            println!(
                "Kamino USDC reserve: {} USDC available, flash fee {:.3} bps",
                ex.reserve.available_raw / 1_000_000,
                ex.reserve.flash_fee * 1e4
            );
            let r = ex.simulate_guarded(&mint, size, with_usdc_buffer, min_profit).await?;
            print_sim(&r);
            // log it like the watcher does, so the dashboard's simulation panel shows it
            if !with_usdc_buffer && min_profit.is_none() {
                let token = symbol.unwrap_or_else(|| format!("{}…{}", &mint[..4], &mint[mint.len() - 4..]));
                let line = serde_json::json!({"ts": chrono::Utc::now(), "manual": true,
                    "signal": {"token": token, "token_mint": mint}, "sim": r});
                append_line(&cfg.execution.simulated_jsonl, &line.to_string())?;
            }
            Ok(())
        }
        Cmd::Roundtrip { mint, sizes } => {
            let mut ex = cfg.execution.clone();
            if let Some(s) = sizes {
                ex.ladder_usd = s;
            }
            let jup = jupiter::Jupiter::new(&ex)?;
            let v = jup.verify(&ex, &mint, None).await;
            print_verification(&mint, &v);
            Ok(())
        }
        Cmd::Scan { verify_top } => {
            let reg = Registry::default();
            let cg = CoinGecko::new(&cfg.coingecko)?;
            Discovery::new(&cfg, &cg, &reg).refresh().await?;
            reg.resolve_onchain(&rpc).await?;
            poll_once(&rpc, &reg).await?;
            let open = market_hours::us_market_open(chrono::Utc::now());
            println!("US equity session open: {open}");
            let snap = reg.snapshot();
            output::print_table(
                "CoinGecko prices (lagging, fees estimated where unknown)",
                &spread::evaluate(&snap, &cfg, Source::CoinGecko, open),
            );
            let live = spread::evaluate(&snap, &cfg, Source::Live, open);
            output::print_table("Live on-chain mid prices (supported DEXes only)", &live);

            let to_verify: Vec<_> = live
                .iter()
                .enumerate()
                .filter(|(i, o)| o.actionable || (*i < verify_top && !o.suspect))
                .map(|(_, o)| o)
                .collect();
            if !to_verify.is_empty() {
                println!(
                    "\n== Jupiter round-trip verification (USDC -> token -> USDC, best routes) =="
                );
                let jup = jupiter::Jupiter::new(&cfg.execution)?;
                for o in to_verify {
                    let v = jup
                        .verify(&cfg.execution, &o.token_mint, o.est_size_usd)
                        .await;
                    print_verification(&o.token, &v);
                }
            }
            Ok(())
        }
        Cmd::Watch {
            feed,
            dashboard,
            no_dashboard,
            live,
        } => watch(cfg, rpc, feed, (!no_dashboard).then_some(dashboard), live).await,
        Cmd::LiveCheck { mint } => {
            let jup = jupiter::Jupiter::new(&cfg.execution)?;
            let ex = executor::Executor::new(&cfg.execution, &rpc, &jup).await?;
            live::live_check(&cfg, &rpc, &ex, mint.as_deref()).await
        }
    }
}

async fn poll_once(rpc: &Rpc, reg: &Registry) -> Result<()> {
    let addrs = reg.live_addresses();
    if addrs.is_empty() {
        return Ok(());
    }
    let (slot, accts) = rpc.get_multiple(&addrs).await?;
    for (a, acct) in addrs.iter().zip(accts) {
        let kind = reg.pools.get(a).and_then(|p| p.kind);
        if let (Some(acct), Some(kind)) = (acct, kind) {
            reg.apply_account(a, kind, &acct.data, slot);
        }
    }
    if let Err(e) = reg.refresh_aux(rpc).await {
        tracing::warn!(error = %format_args!("{e:#}"), "aux refresh (DLMM bins, AMM vaults) failed");
    }
    Ok(())
}

async fn watch(cfg: Config, rpc: Rpc, feed: Feed, dashboard_addr: Option<String>, live: bool) -> Result<()> {
    // Live sending needs both the flag and the config switch, and a keypair that matches.
    let trader = if live {
        if !cfg.live.enabled {
            bail!("--live given but `[live] enabled = false` in the config: refusing to send");
        }
        let t = live::LiveTrader::new(&cfg)?;
        tracing::warn!(wallet = %t.wallet(), max_trade_usd = cfg.live.max_trade_usd,
            min_profit_usd = cfg.live.min_profit_usd, "LIVE trading on: guarded bundles go to Jito");
        Some(t)
    } else {
        None
    };
    let cfg = Arc::new(cfg);
    let reg = Arc::new(Registry::default());
    reg.jump_centibps
        .store((cfg.live.jump_bps.max(0.0) * 100.0) as u64, std::sync::atomic::Ordering::Relaxed);
    let wake = Arc::new(Notify::new());
    let dash: dashboard::SharedFeed = Default::default();
    {
        let mut d = dash.lock().unwrap();
        d.started = Some(chrono::Utc::now());
        let (v, s) = d.load_history(&cfg.execution.verified_jsonl, &cfg.execution.simulated_jsonl);
        if v + s > 0 {
            tracing::info!(verifications = v, simulations = s, "dashboard history reloaded");
        }
    }
    if let Some(addr) = dashboard_addr {
        tokio::spawn(dashboard::serve(
            addr,
            reg.clone(),
            cfg.clone(),
            dash.clone(),
        ));
    }

    // Task A: CoinGecko discovery loop
    {
        let (cfg, reg, rpc) = (cfg.clone(), reg.clone(), rpc.clone());
        tokio::spawn(async move {
            let cg = match CoinGecko::new(&cfg.coingecko) {
                Ok(c) => c,
                Err(e) => {
                    tracing::error!(error = %format_args!("{e:#}"), "CoinGecko client");
                    std::process::exit(1);
                }
            };
            let mut disc = Discovery::new(&cfg, &cg, &reg);
            loop {
                match disc.refresh().await {
                    Ok(n) => {
                        tracing::info!(new_pools = n, total = reg.pools.len(), "discovery refresh")
                    }
                    Err(e) => tracing::warn!(error = %format_args!("{e:#}"), "discovery failed"),
                }
                if let Err(e) = reg.resolve_onchain(&rpc).await {
                    tracing::warn!(error = %format_args!("{e:#}"), "on-chain resolve failed");
                }
                tokio::time::sleep(Duration::from_secs(cfg.coingecko.refresh_secs)).await;
            }
        });
    }

    // Task B: live pool state feed
    match feed {
        Feed::Ws => {
            tokio::spawn(ws::run(cfg.rpc.ws_url.clone(), reg.clone(), wake.clone()));
            // DLMM bins and AMM vaults aren't in the ws subscription: poll them.
            let (reg, rpc, wake) = (reg.clone(), rpc.clone(), wake.clone());
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(3));
                loop {
                    tick.tick().await;
                    match reg.refresh_aux(&rpc).await {
                        Ok(()) => wake.notify_one(),
                        Err(e) => {
                            tracing::warn!(error = %format_args!("{e:#}"), "aux refresh (DLMM bins, AMM vaults) failed")
                        }
                    }
                }
            });
        }
        Feed::Poll => {
            let (reg, rpc, wake, ms) = (reg.clone(), rpc.clone(), wake.clone(), cfg.rpc.poll_ms);
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(ms));
                loop {
                    tick.tick().await;
                    match poll_once(&rpc, &reg).await {
                        Ok(()) => wake.notify_one(),
                        Err(e) => tracing::warn!(error = %format_args!("{e:#}"), "poll failed"),
                    }
                }
            });
        }
    }

    // Task C1: Jupiter verifier. Serialises quote calls (free key ~1 req/s) and logs
    // every verdict to verified.jsonl. The executor will hang off this next.
    let (verify_tx, mut verify_rx) = tokio::sync::mpsc::channel::<spread::Opportunity>(64);
    // one Jupiter client (one rate limit) shared by the verifier and the venue pricer
    let jup = Arc::new(jupiter::Jupiter::new(&cfg.execution)?);
    tokio::spawn(venue::run(cfg.clone(), reg.clone(), jup.clone(), wake.clone()));
    {
        let cfg = cfg.clone();
        let dash = dash.clone();
        let reg = reg.clone();
        let mut trader = trader;
        dash.lock().unwrap().live_on = trader.is_some();
        tokio::spawn(async move {
            let rpc = match rpc::Rpc::new(&cfg.rpc.http_url) {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!(error = %format_args!("{e:#}"), "RPC client");
                    return;
                }
            };
            // CoinGecko trades endpoint: how recently each leg's pool actually traded
            let cg_activity = CoinGecko::new(&cfg.coingecko).ok();
            let executor = if cfg.execution.simulate_verified || trader.is_some() {
                match executor::Executor::new(&cfg.execution, &rpc, &jup).await {
                    Ok(x) => {
                        dash.lock().unwrap().kamino = Some(serde_json::json!({
                            "reserve": x.reserve.address.to_string(),
                            "available_usdc": x.reserve.available_raw as f64 / 1e6,
                            "flash_fee_bps": x.reserve.flash_fee * 1e4,
                        }));
                        Some(x)
                    }
                    Err(e) => {
                        tracing::warn!(error = %format_args!("{e:#}"), "executor unavailable; verifying only");
                        None
                    }
                }
            } else {
                None
            };
            let mut last: std::collections::HashMap<String, std::time::Instant> =
                Default::default();
            let cooldown = Duration::from_secs(cfg.execution.verify_cooldown_secs);
            while let Some(o) = verify_rx.recv().await {
                // a big swap just moved one of this route's pools: skip the cooldown
                let jump = reg.recent_jump(&o.token_mint, &[&o.buy.pool, &o.sell.pool], JUMP_FRESH_SECS);
                if jump.is_none()
                    && last
                        .get(&o.token_mint)
                        .is_some_and(|t| t.elapsed() < cooldown)
                {
                    continue;
                }
                last.insert(o.token_mint.clone(), std::time::Instant::now());
                // Live fast path: build, guard, sign and send straight away. Jupiter's own
                // quote inside the build is the check; the on-chain guard makes a loss revert.
                if let (Some(t), Some(ex)) = (trader.as_mut(), executor.as_ref()) {
                    let sol_usd = reg.snapshot().usdc_rate(dex::WSOL, true).map(|r| r.0);
                    if let Some(tu) = t.maybe_topup(&jup, &rpc, sol_usd).await {
                        let line = serde_json::json!({"ts": chrono::Utc::now(), "topup": tu});
                        dash.lock().unwrap().topup(line.clone(), &tu);
                        let _ = append_line(&cfg.live.live_jsonl, &line.to_string());
                    }
                    let r = t.attempt(ex, &rpc, &o, sol_usd, jump).await;
                    tracing::info!(token = %o.token, outcome = %r.outcome, quoted = ?r.quoted_profit_usd,
                        bundle = ?r.bundle_id, status = ?r.bundle_status, ms = r.latency_ms, error = ?r.error, "LIVE");
                    let line = serde_json::json!({"ts": chrono::Utc::now(), "signal": o, "live": r});
                    dash.lock().unwrap().live_attempt(line.clone(), &r);
                    let _ = append_line(&cfg.live.live_jsonl, &line.to_string());
                    continue;
                }
                let mut activity = Vec::new();
                if let Some(cg) = &cg_activity {
                    for pool in [&o.buy.pool, &o.sell.pool] {
                        match cg.pool_activity(pool).await {
                            Ok(a) => activity.push(serde_json::to_value(a).unwrap_or_default()),
                            Err(e) => tracing::debug!(%pool, error = %format_args!("{e:#}"), "pool activity"),
                        }
                    }
                }
                let v = jup
                    .verify(&cfg.execution, &o.token_mint, o.est_size_usd)
                    .await;
                let best = v.best.as_ref().map(|b| b.profit_usd).unwrap_or(f64::NAN);
                {
                    let mut d = dash.lock().unwrap();
                    let route = dashboard::Feed::route_key(&o.buy.pool, &o.sell.pool);
                    d.route_verdict(&route, !v.profitable && v.error.is_none());
                    if v.profitable || v.error.is_some() {
                        d.rejected.remove(&o.token_mint);
                    } else {
                        d.rejected
                            .insert(o.token_mint.clone(), (chrono::Utc::now(), o.net_bps));
                    }
                }
                if v.profitable {
                    tracing::info!(token = %o.token, profit_usd = format!("{best:.4}"), "VERIFIED by Jupiter");
                } else {
                    tracing::info!(token = %o.token, best_profit_usd = format!("{best:.4}"), "rejected by Jupiter");
                }
                if let (true, Some(ex), Some(b)) =
                    (v.profitable, executor.as_ref(), v.best.as_ref())
                {
                    match ex.simulate(&o.token_mint, b.size_usd, false).await {
                        Ok(r) => {
                            tracing::info!(
                                token = %o.token, success = r.success,
                                quoted = format!("{:.4}", r.quoted_profit_usd),
                                delta = ?r.usdc_delta, error = ?r.error, "SIMULATED"
                            );
                            let line = serde_json::json!({"ts": chrono::Utc::now(), "signal": o, "sim": r});
                            dash.lock().unwrap().simulation(line.clone(), r.success);
                            let _ = append_line(&cfg.execution.simulated_jsonl, &line.to_string());
                        }
                        Err(e) => {
                            tracing::warn!(token = %o.token, error = %format_args!("{e:#}"), "simulation failed to build")
                        }
                    }
                }
                let line = serde_json::json!({"ts": chrono::Utc::now(), "signal": o, "verification": v, "activity": activity});
                dash.lock()
                    .unwrap()
                    .verification(line.clone(), v.profitable);
                if let Err(e) = append_line(&cfg.execution.verified_jsonl, &line.to_string()) {
                    tracing::warn!(error = %format_args!("{e:#}"), "writing verified.jsonl");
                }
            }
        });
    }

    // Task C2: evaluate spreads on every update, at most every 200ms.
    let mut sink = output::Sink::new(&cfg.output.opportunities_jsonl, cfg.output.dedupe_secs);
    let mut summary = tokio::time::interval(Duration::from_secs(60));
    summary.tick().await;
    loop {
        tokio::select! {
            _ = wake.notified() => {
                let open = market_hours::us_market_open(chrono::Utc::now());
                let opps = spread::evaluate(&reg.snapshot(), &cfg, Source::Live, open);
                // Hold back tokens Jupiter just rejected (unless the edge grew materially).
                let fresh: Vec<spread::Opportunity> = {
                    let mut d = dash.lock().unwrap();
                    d.evaluations += 1;
                    d.route_checks += opps.len() as u64;
                    d.above_threshold += opps.iter().filter(|o| o.actionable).count() as u64;
                    // closest call: highest net edge relative to its class bar, among routes
                    // big enough to matter (an edge only $2 deep isn't a near miss)
                    let min_profit = cfg.thresholds.min_profit_usd;
                    if let Some(best) = opps
                        .iter()
                        .filter(|o| !o.suspect && o.est_profit_usd.is_none_or(|p| p >= min_profit))
                        .max_by(|a, b| (a.net_bps - a.min_net_bps).total_cmp(&(b.net_bps - b.min_net_bps)))
                    {
                        let margin = best.net_bps - best.min_net_bps;
                        if d.closest.as_ref().is_none_or(|(_, m)| margin > *m) {
                            d.closest = Some((serde_json::to_value(best)?, margin));
                        }
                    }
                    opps.iter()
                        .filter(|o| o.actionable)
                        .filter(|o| {
                            let route = dashboard::Feed::route_key(&o.buy.pool, &o.sell.pool);
                            let jumped = reg
                                .recent_jump(&o.token_mint, &[&o.buy.pool, &o.sell.pool], JUMP_FRESH_SECS)
                                .is_some();
                            let held = !jumped
                                && (d.route_muted(&route, cfg.execution.repeat_reject_mute_secs)
                                    || d.suppress(&o.token_mint, o.net_bps, cfg.execution.reject_cooldown_secs));
                            d.suppressed_total += held as u64;
                            !held
                        })
                        .cloned()
                        .collect()
                };
                for o in sink.record(&fresh)? {
                    dash.lock().unwrap().signal(serde_json::to_value(&o)?);
                }
                for o in &fresh {
                    let _ = verify_tx.try_send(o.clone()); // drop if verifier is busy
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            _ = summary.tick() => {
                let open = market_hours::us_market_open(chrono::Utc::now());
                let opps = spread::evaluate(&reg.snapshot(), &cfg, Source::Live, open);
                output::print_table("live spreads (60s summary)", &opps);
            }
        }
    }
}

/// How long after a price jump its route skips the verify cooldown and rejection mutes.
const JUMP_FRESH_SECS: i64 = 30;

fn append_line(path: &str, line: &str) -> Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{line}")?;
    Ok(())
}

fn print_sim(r: &executor::SimReport) {
    println!(
        "simulation  {} USDC -> {} -> USDC",
        r.size_usd, r.token_mint
    );
    println!(
        "  wallet     {}{}",
        r.wallet,
        if r.impersonated {
            "  (impersonated funded account, sigVerify off)"
        } else {
            ""
        }
    );
    println!(
        "  routes     [{}] | [{}]",
        r.leg1_route.join(">"),
        r.leg2_route.join(">")
    );
    println!(
        "  tx         {} instructions, {} bytes ({}), CU used {:?}",
        r.instructions,
        r.tx_bytes,
        if r.fits { "fits" } else { "TOO LARGE > 1232" },
        r.units_consumed
    );
    if let Some(g) = r.guard_usdc {
        println!("  guard      wallet must hold >= {g:.6} USDC before the repay, or the tx fails");
    }
    println!(
        "  quoted     profit ${:.4} (Kamino fee ${:.4}, tip {} lamports)",
        r.quoted_profit_usd, r.kamino_fee_usd, r.tip_lamports
    );
    if r.success {
        println!("  RESULT     SUCCESS, USDC delta {:?}", r.usdc_delta);
    } else {
        println!(
            "  RESULT     REVERTED: {}",
            r.error.as_deref().unwrap_or("?")
        );
    }
    for l in &r.logs_tail {
        println!("    | {}", l.chars().take(160).collect::<String>());
    }
}

fn print_verification(token: &str, v: &jupiter::Verification) {
    println!(
        "  {token}: {}",
        if v.profitable {
            "PROFITABLE"
        } else {
            "not profitable"
        }
    );
    for rt in &v.ladder {
        println!(
            "    ${:>8.0} -> ${:>10.4}  flash ${:.3}  tx ${:.2}  => profit ${:>8.4}   [{} | {}]",
            rt.size_usd,
            rt.back_usd,
            rt.flash_fee_usd,
            rt.tx_cost_usd,
            rt.profit_usd,
            rt.leg1_route.join(">"),
            rt.leg2_route.join(">")
        );
    }
    if let Some(e) = &v.error {
        println!("    error: {e}");
    }
}

fn print_pools(reg: &Registry) {
    let mut pools: Vec<_> = reg.pools.iter().map(|p| p.value().clone()).collect();
    pools.sort_by(|a, b| {
        (
            a.class.as_str(),
            a.token_symbol(),
            -(a.info.reserve_usd as i64),
        )
            .cmp(&(
                b.class.as_str(),
                b.token_symbol(),
                -(b.info.reserve_usd as i64),
            ))
    });
    let snap = reg.snapshot();
    println!(
        "{:<8} {:<5} {:<10} {:<8} {:<16} {:>12} {:>12} {:>14} {:>14}  pool",
        "class", "role", "token", "quote", "dex", "reserve $", "vol24h $", "cg px", "live px"
    );
    for p in pools {
        let cg_px = p
            .info
            .price_usd_of(&p.token_mint)
            .zip(p.info.price_usd_of(p.quote_mint()))
            .map(|(t, q)| format!("{:.8}", t / q))
            .unwrap_or_else(|| "-".into());
        let live_px = snap
            .live_price(&p, &p.token_mint)
            .map(|x| format!("{x:.8}"))
            .unwrap_or_else(|| "-".into());
        println!(
            "{:<8} {:<5} {:<10} {:<8} {:<16} {:>12.0} {:>12.0} {:>14} {:>14}  {}",
            if p.role == Role::Rate {
                "-"
            } else {
                p.class.as_str()
            },
            if p.role == Role::Rate {
                "rate"
            } else {
                "asset"
            },
            p.token_symbol(),
            p.quote_symbol(),
            p.info.dex_id,
            p.info.reserve_usd,
            p.info.volume_24h_usd,
            cg_px,
            live_px,
            p.info.address
        );
    }
}

async fn verify_pool(rpc: &Rpc, address: &str) -> Result<()> {
    let Some(acct) = rpc.get_account(address).await? else {
        bail!("account {address} not found");
    };
    let Some(kind) = dex::PoolKind::from_owner(&acct.owner) else {
        bail!("unsupported pool program {}", acct.owner);
    };
    let d = dex::decode(kind, &acct.data)?;
    let (_, mints) = rpc
        .get_multiple(&[d.mint_a.clone(), d.mint_b.clone()])
        .await?;
    let dec = |i: usize| -> Result<u8> {
        let a = mints[i]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("mint missing"))?;
        dex::decode_mint_decimals(&a.data)
    };
    let (da, db) = (dec(0)?, dec(1)?);
    let fee = match (&d.fee_rate, &d.fee_config) {
        (Some(f), _) => *f,
        (None, Some(c)) => match rpc.get_account(c).await? {
            Some(a) => dex::decode_clmm_fee(&a.data)?,
            None => f64::NAN,
        },
        _ => f64::NAN,
    };
    println!("pool      {address}");
    println!("kind      {kind:?}");
    println!("mint_a    {} (decimals {da})", d.mint_a);
    println!("mint_b    {} (decimals {db})", d.mint_b);
    println!("price     1 A = {:.8} B", d.price_b_per_a(da, db));
    println!("          1 B = {:.8} A", 1.0 / d.price_b_per_a(da, db));
    println!("fee       {:.2} bps", fee * 1e4);
    Ok(())
}

/// Load `KEY=value` lines from `./.env` (gitignored) without overriding variables that
/// are already set. Keeps API keys out of config.toml and out of the repo.
fn load_dotenv() {
    let Ok(text) = std::fs::read_to_string(".env") else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        if let Some((k, v)) = line.split_once('=') {
            let (k, v) = (k.trim(), v.trim().trim_matches('"').trim_matches('\''));
            if !k.is_empty() && std::env::var_os(k).is_none() {
                std::env::set_var(k, v);
            }
        }
    }
}
