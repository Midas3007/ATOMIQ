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
    pub fn simulation(&mut self, v: Value, success: bool) {
        self.simulated_total += 1;
        self.simulated_success += success as u64;
        Self::push(&mut self.simulations, v);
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
                tracing::error!(error = %e, "dashboard server stopped");
            }
        }
        Err(e) => tracing::error!(error = %e, %addr, "dashboard could not bind"),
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
                          "cg_vs_live_bps": gap_bps}),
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
            "median_cg_vs_live_bps": median_gap,
        },
        "thresholds": {
            "stock": cfg.thresholds.stock_min_net_bps,
            "stock_closed": cfg.thresholds.stock_closed_min_net_bps,
            "fx": cfg.thresholds.fx_min_net_bps,
            "alt": cfg.thresholds.alt_min_net_bps,
            "longtail": cfg.thresholds.longtail_min_net_bps,
        },
        "opportunities": live.iter().take(40).collect::<Vec<_>>(),
        "tokens": token_list,
        "signals": f.signals,
        "verifications": f.verifications,
        "simulations": f.simulations,
    })
}
