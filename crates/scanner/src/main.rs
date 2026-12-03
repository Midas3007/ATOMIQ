mod coingecko;
mod config;
mod dex;
mod discovery;
mod market_hours;
mod output;
mod registry;
mod rpc;
mod spread;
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
    /// One-shot: discovery + a single on-chain snapshot, prints CoinGecko vs live spreads
    Scan,
    /// Continuous live scanning; actionable spreads go to the JSONL file
    Watch {
        #[arg(long, value_enum, default_value_t = Feed::Poll)]
        feed: Feed,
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
        Cmd::Scan => {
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
            output::print_table(
                "Live on-chain mid prices (supported DEXes only)",
                &spread::evaluate(&snap, &cfg, Source::Live, open),
            );
            Ok(())
        }
        Cmd::Watch { feed } => watch(cfg, rpc, feed).await,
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
    Ok(())
}

async fn watch(cfg: Config, rpc: Rpc, feed: Feed) -> Result<()> {
    let cfg = Arc::new(cfg);
    let reg = Arc::new(Registry::default());
    let wake = Arc::new(Notify::new());

    // Task A: CoinGecko discovery loop
    {
        let (cfg, reg, rpc) = (cfg.clone(), reg.clone(), rpc.clone());
        tokio::spawn(async move {
            let cg = match CoinGecko::new(&cfg.coingecko) {
                Ok(c) => c,
                Err(e) => {
                    tracing::error!(error = %e, "CoinGecko client");
                    std::process::exit(1);
                }
            };
            let mut disc = Discovery::new(&cfg, &cg, &reg);
            loop {
                match disc.refresh().await {
                    Ok(n) => {
                        tracing::info!(new_pools = n, total = reg.pools.len(), "discovery refresh")
                    }
                    Err(e) => tracing::warn!(error = %e, "discovery failed"),
                }
                if let Err(e) = reg.resolve_onchain(&rpc).await {
                    tracing::warn!(error = %e, "on-chain resolve failed");
                }
                tokio::time::sleep(Duration::from_secs(cfg.coingecko.refresh_secs)).await;
            }
        });
    }

    // Task B: live pool state feed
    match feed {
        Feed::Ws => {
            tokio::spawn(ws::run(cfg.rpc.ws_url.clone(), reg.clone(), wake.clone()));
        }
        Feed::Poll => {
            let (reg, rpc, wake, ms) = (reg.clone(), rpc.clone(), wake.clone(), cfg.rpc.poll_ms);
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(ms));
                loop {
                    tick.tick().await;
                    match poll_once(&rpc, &reg).await {
                        Ok(()) => wake.notify_one(),
                        Err(e) => tracing::warn!(error = %e, "poll failed"),
                    }
                }
            });
        }
    }

    // Task C (scanner half): evaluate spreads on every update, at most every 200ms.
    // The executor (Jupiter + Kamino + Jito) will consume these opportunities next.
    let mut sink = output::Sink::new(&cfg.output.opportunities_jsonl, cfg.output.dedupe_secs);
    let mut summary = tokio::time::interval(Duration::from_secs(60));
    summary.tick().await;
    loop {
        tokio::select! {
            _ = wake.notified() => {
                let open = market_hours::us_market_open(chrono::Utc::now());
                let opps = spread::evaluate(&reg.snapshot(), &cfg, Source::Live, open);
                sink.record(&opps)?;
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
    println!(
        "{:<8} {:<5} {:<10} {:<8} {:<16} {:>12} {:>12} {:>6}  {}",
        "class", "role", "token", "quote", "dex", "reserve $", "vol24h $", "live", "pool"
    );
    for p in pools {
        println!(
            "{:<8} {:<5} {:<10} {:<8} {:<16} {:>12.0} {:>12.0} {:>6}  {}",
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
            if p.kind.is_some() { "yes" } else { "no" },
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
