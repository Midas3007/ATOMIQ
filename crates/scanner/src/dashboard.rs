//! Local web dashboard: `longtail watch` serves it on http://127.0.0.1:8787.
//! One JSON endpoint (`/api/state`) built from the live registry plus ring buffers
//! of Jupiter verdicts and simulations; the page polls it every 2 s.
//! Everything shown is real pipeline output; nothing is mocked.

use crate::config::Config;
use crate::market_hours;
use crate::registry::{Registry, Role};
use crate::spread::{self, Source};
use axum::{extract::State, response::Html, routing::get, Json, Router};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

const MAX_ITEMS: usize = 60;

#[derive(Default)]
pub struct Feed {
    pub started: Option<DateTime<Utc>>,
    pub signals_total: u64,
    pub verified_total: u64,
    pub verified_profitable: u64,
    pub simulated_total: u64,
    pub simulated_success: u64,
    pub verifications: VecDeque<Value>,
    pub simulations: VecDeque<Value>,
    pub signals: VecDeque<Value>,
    pub kamino: Option<Value>,
    /// token mint -> (when Jupiter rejected it, signal net bps at that time)
    pub rejected: std::collections::HashMap<String, (DateTime<Utc>, f64)>,
    pub suppressed_total: u64,
    /// "buy_pool>sell_pool" -> (consecutive Jupiter rejections, when the last one happened)
    pub route_rejections: std::collections::HashMap<String, (u32, DateTime<Utc>)>,
    /// spread evaluations run (one per pool-state update batch)
    pub evaluations: u64,
    /// best route per token, summed over evaluations
    pub route_checks: u64,
    /// of those, routes whose fee-netted edge beat the class threshold
    pub above_threshold: u64,
    /// best fee-netted edge seen since start, relative to its class bar: (route, margin bps)
    pub closest: Option<(Value, f64)>,
    /// live sending switched on for this run (`watch --live` with `[live] enabled`)
    pub live_on: bool,
    pub live_attempts: u64,
    /// bundles actually handed to Jito
    pub live_sent: u64,
    /// bundles Jito reports as landed on-chain
    pub live_landed: u64,
    pub live: VecDeque<Value>,
    /// gas top-ups that confirmed, and the latest one (any outcome)
    pub topups_ok: u64,
    pub last_topup: Option<Value>,
}

impl Feed {
    fn push(q: &mut VecDeque<Value>, v: Value) {
        q.push_front(v);
        q.truncate(MAX_ITEMS);
    }
    pub fn signal(&mut self, v: Value) {
        self.signals_total += 1;
        Self::push(&mut self.signals, v);
    }
    pub fn verification(&mut self, v: Value, profitable: bool) {
        self.verified_total += 1;
        self.verified_profitable += profitable as u64;
        Self::push(&mut self.verifications, v);
    }
    pub fn live_attempt(&mut self, v: Value, r: &crate::live::LiveReport) {
        self.live_attempts += 1;
        self.live_sent += r.bundle_id.is_some() as u64;
        self.live_landed += r.landed_slot.is_some() as u64;
        Self::push(&mut self.live, v);
    }
    pub fn topup(&mut self, v: Value, t: &crate::live::TopUp) {
        self.topups_ok += (t.outcome == "confirmed") as u64;
        self.last_topup = Some(v);
    }
    pub fn simulation(&mut self, v: Value, success: bool) {
        self.simulated_total += 1;
        self.simulated_success += success as u64;
        Self::push(&mut self.simulations, v);
    }
}

impl Feed {
    /// Reload the most recent Jupiter verdicts and simulations from their .jsonl logs, so
    /// a restart doesn't blank the feeds. Returns (verifications, simulations) loaded.
    pub fn load_history(&mut self, verified_jsonl: &str, simulated_jsonl: &str) -> (usize, usize) {
        fn tail(path: &str) -> Vec<Value> {
            let Ok(text) = std::fs::read_to_string(path) else {
                return Vec::new();
            };
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            lines[lines.len().saturating_sub(MAX_ITEMS)..]
                .iter()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        }
        let v = tail(verified_jsonl);
        for x in &v {
            let ok = x["verification"]["profitable"].as_bool().unwrap_or(false);
            self.verification(x.clone(), ok);
        }
        let s = tail(simulated_jsonl);
        for x in &s {
            let ok = x["sim"]["success"].as_bool().unwrap_or(false);
            self.simulation(x.clone(), ok);
        }
        (v.len(), s.len())
    }

    pub fn route_key(buy_pool: &str, sell_pool: &str) -> String {
        format!("{buy_pool}>{sell_pool}")
    }

    /// Record a Jupiter verdict for a route: rejections count up, anything else resets.
    pub fn route_verdict(&mut self, route: &str, rejected: bool) {
        if rejected {
            let e = self.route_rejections.entry(route.to_string()).or_insert((0, Utc::now()));
            e.0 += 1;
            e.1 = Utc::now();
        } else {
            self.route_rejections.remove(route);
        }
    }

    /// True if this exact pool pair was rejected by Jupiter at least twice in a row within
    /// `mute_secs`, whatever its edge now.
    pub fn route_muted(&mut self, route: &str, mute_secs: u64) -> bool {
        match self.route_rejections.get(route).copied() {
            Some((n, at)) if (Utc::now() - at).num_seconds() <= mute_secs as i64 => n >= 2,
            Some(_) => {
                self.route_rejections.remove(route);
                false
            }
            None => false,
        }
    }

    /// True if Jupiter rejected this token within `cooldown_secs` and the edge hasn't
    /// grown materially since. Counts suppressed signals for the dashboard.
    pub fn suppress(&mut self, mint: &str, net_bps: f64, cooldown_secs: u64) -> bool {
        let Some((at, rejected_bps)) = self.rejected.get(mint).copied() else {
            return false;
        };
        if (Utc::now() - at).num_seconds() > cooldown_secs as i64 {
            self.rejected.remove(mint);
            return false;
        }
        net_bps < rejected_bps + (0.25 * rejected_bps.abs()).max(10.0)
    }
}

pub type SharedFeed = Arc<Mutex<Feed>>;

#[derive(Clone)]
struct AppState {
    reg: Arc<Registry>,
    cfg: Arc<Config>,
    feed: SharedFeed,
}

pub async fn serve(addr: String, reg: Arc<Registry>, cfg: Arc<Config>, feed: SharedFeed) {
    let app = Router::new()
        .route("/", get(index))
        .route("/api/state", get(state))
        .with_state(AppState { reg, cfg, feed });
    match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => {
            tracing::info!("dashboard on http://{addr}");
            if let Err(e) = axum::serve(listener, app).await {
                tracing::error!(error = %format_args!("{e:#}"), "dashboard server stopped");
            }
        }
        Err(e) => {
            tracing::error!(error = %format_args!("{e:#}"), %addr, "dashboard could not bind")
        }
    }
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

async fn state(State(s): State<AppState>) -> Json<Value> {
    Json(build_state(&s.reg, &s.cfg, &s.feed))
}

pub fn build_state(reg: &Registry, cfg: &Config, feed: &SharedFeed) -> Value {
    let now = Utc::now();
    let open = market_hours::us_market_open(now);
    let snap = reg.snapshot();
    let live = spread::evaluate(&snap, cfg, Source::Live, open);

    // Per-token universe summary + CoinGecko-vs-on-chain price gap per pool.
    let mut tokens: BTreeMap<String, Value> = BTreeMap::new();
    let mut gaps: Vec<f64> = Vec::new();
    let (mut n_pools, mut n_live) = (0usize, 0usize);
    for p in snap.pools.values() {
        if p.role != Role::Asset {
            continue;
        }
        n_pools += 1;
        let live_px = snap.live_price(p, &p.token_mint);
        if live_px.is_some() {
            n_live += 1;
        }
        let cg_px = p
            .info
            .price_usd_of(&p.token_mint)
            .zip(p.info.price_usd_of(p.quote_mint()))
            .map(|(t, q)| t / q);
        let gap_bps = match (live_px, cg_px) {
            (Some(l), Some(c)) if l > 0.0 => Some((c / l - 1.0) * 1e4),
            _ => None,
        };
        if let Some(g) = gap_bps {
            gaps.push(g.abs());
        }
        let e = tokens.entry(p.token_mint.clone()).or_insert_with(|| {
            json!({"token": p.token_symbol(), "mint": p.token_mint, "class": p.class.as_str(),
                   "pools": 0, "live_pools": 0, "reserve_usd": 0.0, "volume_24h_usd": 0.0,
                   "traits": snap.token_traits.get(&p.token_mint),
                   "multiplier": reg.ui_multipliers.get(&p.token_mint).map(|m| *m),
                   "venues": []})
        });
        e["pools"] = json!(e["pools"].as_u64().unwrap_or(0) + 1);
        e["live_pools"] = json!(e["live_pools"].as_u64().unwrap_or(0) + live_px.is_some() as u64);
        e["reserve_usd"] = json!(e["reserve_usd"].as_f64().unwrap_or(0.0) + p.info.reserve_usd);
        e["volume_24h_usd"] =
            json!(e["volume_24h_usd"].as_f64().unwrap_or(0.0) + p.info.volume_24h_usd);
        if let Some(v) = e["venues"].as_array_mut() {
            v.push(
                json!({"dex": p.info.dex_id, "quote": p.quote_symbol(), "pool": p.info.address,
                          "reserve_usd": p.info.reserve_usd, "live": live_px.is_some(),
                          "cg_vs_live_bps": gap_bps, "tx_h1": p.info.tx_h1,
                          "priced_by": match (&p.live, live_px.is_some()) {
                              (Some(l), true) if l.decoded.kind == crate::dex::PoolKind::JupiterQuote => "jupiter-quote",
                              (_, true) => "on-chain",
                              _ => "coingecko",
                          }}),
            );
        }
    }
    gaps.sort_by(f64::total_cmp);
    let median_gap = gaps.get(gaps.len() / 2).copied();

    let best: BTreeMap<String, &spread::Opportunity> =
        live.iter().map(|o| (o.token_mint.clone(), o)).collect();
    let mut token_list: Vec<Value> = tokens
        .into_values()
        .map(|mut t| {
            if let Some(o) = t["mint"].as_str().and_then(|m| best.get(m)) {
                t["best_net_bps"] = json!(o.net_bps);
            }
            t
        })
        .collect();
    token_list.sort_by(|a, b| {
        b["volume_24h_usd"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&a["volume_24h_usd"].as_f64().unwrap_or(0.0))
    });

    let cross_issuer = cross_issuer(reg, &snap);

    let f = feed.lock().unwrap();
    json!({
        "now": now,
        "started": f.started,
        "us_market_open": open,
        "kamino": f.kamino,
        "stats": {
            "tokens": token_list.len(),
            "pools": n_pools,
            "live_pools": n_live,
            "signals_total": f.signals_total,
            "verified_total": f.verified_total,
            "verified_profitable": f.verified_profitable,
            "simulated_total": f.simulated_total,
            "simulated_success": f.simulated_success,
            "suppressed_total": f.suppressed_total,
            "jumps_total": reg.jumps_total.load(std::sync::atomic::Ordering::Relaxed),
            "live_on": f.live_on,
            "live_attempts": f.live_attempts,
            "live_sent": f.live_sent,
            "live_landed": f.live_landed,
            "topups_ok": f.topups_ok,
            "last_topup": f.last_topup,
            "evaluations": f.evaluations,
            "route_checks": f.route_checks,
            "above_threshold": f.above_threshold,
            "closest": f.closest.as_ref().map(|(o, margin)| json!({"route": o, "margin_bps": margin})),
            "median_cg_vs_live_bps": median_gap,
        },
        "thresholds": {
            "stock": cfg.thresholds.stock_min_net_bps,
            "stock_closed": cfg.thresholds.stock_closed_min_net_bps,
            "fx": cfg.thresholds.fx_min_net_bps,
            "alt": cfg.thresholds.alt_min_net_bps,
            "longtail": cfg.thresholds.longtail_min_net_bps,
        },
        "opportunities": live.iter().take(40).map(|o| {
            let mut v = serde_json::to_value(o).unwrap_or(Value::Null);
            if let Some((at, bps)) = f.rejected.get(&o.token_mint) {
                v["jupiter_rejected"] = json!({"at": at, "signal_net_bps": bps});
            }
            v
        }).collect::<Vec<_>>(),
        "tokens": token_list,
        "cross_issuer": cross_issuer,
        "signals": f.signals,
        "verifications": f.verifications,
        "simulations": f.simulations,
        "live": f.live,
    })
}

/// Live Solana price of `mint` in USDC: median across its live pools (USDC-normalised).
fn live_usdc_price(snap: &crate::registry::Snapshot, mint: &str) -> Option<f64> {
    let mut px: Vec<f64> = snap
        .pools
        .values()
        .filter(|p| p.role == Role::Asset && p.token_mint == mint)
        .filter_map(|p| {
            let q = p.quote_mint();
            Some(snap.live_price(p, mint)? * snap.usdc_rate(q, true)?.0)
        })
        .filter(|x| x.is_finite() && *x > 0.0)
        .collect();
    if px.is_empty() {
        return None;
    }
    px.sort_by(f64::total_cmp);
    Some(px[px.len() / 2])
}

/// Same stock, two issuers: the xStock's live Solana price against CoinGecko's aggregate
/// price for the other issuer's token (Ondo), each divided by its own Token-2022
/// scaled-UI multiplier so the gap is per share. CoinGecko quotes these tokens per raw
/// token (its NVDAx price matches the raw pool price), hence the division.
fn cross_issuer(reg: &Registry, snap: &crate::registry::Snapshot) -> Vec<Value> {
    let mut rows: Vec<Value> = reg
        .issuer_twins()
        .into_iter()
        .filter_map(|(mint, twin)| {
            let live = live_usdc_price(snap, &mint)?;
            let twin_px = twin.price_usd.filter(|p| *p > 0.0)?;
            let m_x = reg.ui_multipliers.get(&mint).map(|m| *m).unwrap_or(1.0);
            let m_t = reg
                .ui_multipliers
                .get(&twin.mint)
                .map(|m| *m)
                .unwrap_or(1.0);
            let cg_self = reg.cg_coins.get(&mint).and_then(|c| c.price_usd);
            let sym = snap
                .pools
                .values()
                .find(|p| p.token_mint == mint)
                .map(|p| p.token_symbol().to_string())
                .unwrap_or_default();
            let per_share_gap = ((live / m_x) / (twin_px / m_t) - 1.0) * 1e4;
            Some(json!({
                "token": sym, "mint": mint,
                "live_usdc": live, "multiplier": m_x,
                "cg_price": cg_self,
                "cg_vs_live_bps": cg_self.map(|c| (c / live - 1.0) * 1e4),
                "twin_symbol": format!("{}on", twin.symbol.to_uppercase().strip_suffix("ON").unwrap_or(&twin.symbol)),
                "twin_id": twin.id, "twin_mint": twin.mint,
                "twin_cg_price": twin_px, "twin_multiplier": m_t,
                "twin_volume_24h_usd": twin.volume_24h_usd,
                "raw_gap_bps": (live / twin_px - 1.0) * 1e4,
                "per_share_gap_bps": per_share_gap,
                // same source and same lag on both sides: CoinGecko xStock vs CoinGecko twin
                "cg_per_share_gap_bps": cg_self.map(|c| ((c / m_x) / (twin_px / m_t) - 1.0) * 1e4),
            }))
        })
        .collect();
    rows.sort_by(|a, b| {
        b["per_share_gap_bps"]
            .as_f64()
            .unwrap_or(0.0)
            .abs()
            .total_cmp(&a["per_share_gap_bps"].as_f64().unwrap_or(0.0).abs())
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reload_keeps_newest_first() {
        let dir = std::env::temp_dir().join(format!("atomiq-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = dir.join("v.jsonl");
        std::fs::write(
            &v,
            "{\"ts\":\"a\",\"verification\":{\"profitable\":false}}\n\n{\"ts\":\"b\",\"verification\":{\"profitable\":true}}\nnot json\n",
        )
        .unwrap();
        let mut f = Feed::default();
        let (nv, ns) = f.load_history(v.to_str().unwrap(), dir.join("missing").to_str().unwrap());
        assert_eq!((nv, ns), (2, 0));
        assert_eq!(f.verifications[0]["ts"], "b");
        assert_eq!((f.verified_total, f.verified_profitable), (2, 1));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rejected_tokens_are_held_back_until_the_edge_grows() {
        let mut f = Feed::default();
        assert!(!f.suppress("M", 50.0, 900)); // never rejected
        f.rejected.insert("M".into(), (Utc::now(), 40.0));
        assert!(f.suppress("M", 45.0, 900)); // same mispricing
        assert!(f.suppress("M", 49.9, 900)); // +9.9 bps: below max(10, 25%) = 10
        assert!(!f.suppress("M", 51.0, 900)); // grew past the bar: re-verify
                                              // big edges need 25% more
        f.rejected.insert("B".into(), (Utc::now(), 200.0));
        assert!(f.suppress("B", 240.0, 900));
        assert!(!f.suppress("B", 251.0, 900));
    }

    #[test]
    fn a_pool_pair_rejected_twice_stays_muted_even_if_the_edge_grows() {
        let mut f = Feed::default();
        let r = Feed::route_key("buy", "sell");
        assert!(!f.route_muted(&r, 21_600));
        f.route_verdict(&r, true);
        assert!(!f.route_muted(&r, 21_600)); // one rejection: the edge-growth rule still applies
        f.route_verdict(&r, true);
        assert!(f.route_muted(&r, 21_600)); // two in a row: muted
        assert!(!f.route_muted(&Feed::route_key("buy", "other"), 21_600)); // other routes unaffected
        f.route_verdict(&r, false); // a profitable (or failed) check resets it
        assert!(!f.route_muted(&r, 21_600));
        // cooldown over: forgotten
        f.rejected.insert(
            "O".into(),
            (Utc::now() - chrono::Duration::seconds(901), 40.0),
        );
        assert!(!f.suppress("O", 40.0, 900));
        assert!(!f.rejected.contains_key("O"));
    }
}
