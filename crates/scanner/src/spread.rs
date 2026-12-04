//! Spread engine: for every tracked token, price each pool in USDC (converting
//! SOL/USDT quotes through live QUOTE/USDC pools), find the cheapest and richest
//! venue, and net out swap fees.
//!
//! Routes this finds:
//!   * two-pool:   USDC -> X (pool A) -> USDC (pool B)                 2 swaps
//!   * same quote: SOL  -> X (pool A) -> SOL  (pool B), borrow SOL     2 swaps
//!   * triangular: USDC -> SOL -> X (pool A) -> USDC (pool B)           3-4 swaps
//!
//! Mid prices ignore price impact. Treat `net_bps` as an upper bound and let the
//! executor size the trade with real Jupiter quotes before sending anything.

use crate::config::{AssetClass, Config};
use crate::dex::{PoolKind, USDC};
use crate::registry::{Pool, Role, Snapshot};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;

/// Above this gross edge it's almost always a decode bug, stale pool or broken token.
const SUSPECT_GROSS_BPS: f64 = 1_500.0;
/// Live state older than this is ignored.
const MAX_STALENESS_SECS: i64 = 30;
/// Venue-quoted pools (Jupiter quotes, refreshed about once a minute) stay usable longer.
const VENUE_QUOTE_MAX_AGE_SECS: i64 = 180;
/// Fee assumed for pools whose fee we can't read (CoinGecko-only mode).
const UNKNOWN_FEE: f64 = 0.0030;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Live,
    CoinGecko,
}

#[derive(Debug, Clone, Serialize)]
pub struct Leg {
    pub pool: String,
    pub dex: String,
    pub quote: String,
    pub quote_mint: String,
    pub price_usdc: f64,
    pub pool_fee_bps: f64,
    pub reserve_usd: f64,
    /// USD that moves this pool 1% (linear approx., current tick range). None = unknown.
    pub depth_usd_per_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Opportunity {
    pub ts: DateTime<Utc>,
    pub source: Source,
    pub class: AssetClass,
    pub token: String,
    pub token_mint: String,
    pub buy: Leg,
    pub sell: Leg,
    pub swaps: u8,
    pub gross_bps: f64,
    pub fee_bps: f64,
    pub net_bps: f64,
    pub min_net_bps: f64,
    pub us_market_open: bool,
    pub actionable: bool,
    pub suspect: bool,
    /// Profit-maximising notional under a linear price-impact model, if all legs' depth is known.
    pub est_size_usd: Option<f64>,
    /// Profit at that size, before priority fee and Jito tip.
    pub est_profit_usd: Option<f64>,
}

struct Quote {
    leg: Leg,
    fee: f64,
    rate_fee: f64,
    /// depth (USD per 100% move) of the pool and of its QUOTE/USDC rate pool
    depth: Option<f64>,
    rate_depth: Option<f64>,
}

fn price_leg(snap: &Snapshot, p: &Pool, source: Source) -> Option<Quote> {
    let token = &p.token_mint;
    let quote_mint = p.quote_mint().to_string();
    let (px_in_quote, fee) = match source {
        Source::Live => {
            let live = p.live.as_ref()?;
            let max_age = if live.decoded.kind == PoolKind::JupiterQuote {
                VENUE_QUOTE_MAX_AGE_SECS
            } else {
                MAX_STALENESS_SECS
            };
            if (Utc::now() - live.at).num_seconds() > max_age {
                return None;
            }
            (
                snap.live_price(p, token)?,
                // every swap leg moves the token once, and a transfer fee is charged on it
                snap.live_cost(p)? + snap.transfer_fee(token),
            )
        }
        Source::CoinGecko => {
            // CoinGecko gives USD directly; express it "in quote" so the conversion below is uniform.
            let usd = p.info.price_usd_of(token)?;
            let q_usd = p.info.price_usd_of(&quote_mint)?;
            (
                usd / q_usd,
                p.live.as_ref().map(|l| l.fee).unwrap_or(UNKNOWN_FEE) + snap.transfer_fee(token),
            )
        }
    };
    let (rate, rate_fee) = match snap.usdc_rate(&quote_mint, source == Source::Live) {
        Some(r) => r,
        None if source == Source::CoinGecko => (p.info.price_usd_of(&quote_mint)?, UNKNOWN_FEE),
        None => return None,
    };
    let (depth, rate_depth) = match source {
        Source::Live => (
            snap.depth_usd_per_frac(p, token),
            if quote_mint == USDC {
                Some(f64::INFINITY)
            } else {
                snap.rate_depth_usd_per_frac(&quote_mint)
            },
        ),
        Source::CoinGecko => (None, None),
    };
    Some(Quote {
        depth,
        rate_depth,
        leg: Leg {
            pool: p.info.address.clone(),
            dex: p.info.dex_id.clone(),
            quote: p.quote_symbol().to_string(),
            quote_mint,
            price_usdc: px_in_quote * rate,
            pool_fee_bps: fee * 1e4,
            reserve_usd: p.info.reserve_usd,
            depth_usd_per_pct: depth.map(|d| d / 100.0),
        },
        fee,
        rate_fee,
    })
}

pub fn evaluate(
    snap: &Snapshot,
    cfg: &Config,
    source: Source,
    market_open: bool,
) -> Vec<Opportunity> {
    let mut by_token: HashMap<&str, Vec<&Pool>> = HashMap::new();
    for p in snap.pools.values() {
        if p.role == Role::Asset {
            by_token.entry(p.token_mint.as_str()).or_default().push(p);
        }
    }

    let mut out = Vec::new();
    for (mint, pools) in by_token {
        let quotes: Vec<Quote> = pools
            .iter()
            // A pool with no trades in the last hour (CoinGecko's transactions.h1, refreshed every
            // few minutes) can hold a frozen price the market has moved away from: its on-chain
            // quote looks like an edge nobody can fill. Route only through pools that trade.
            // A pool whose price changed on-chain within the hour is trading, whatever the
            // (up to 5-minute-old) CoinGecko count says.
            .filter(|p| {
                source != Source::Live
                    || p.info.tx_h1 != Some(0)
                    || p.live
                        .as_ref()
                        .and_then(|l| l.moved_at)
                        .is_some_and(|m| (Utc::now() - m).num_seconds() < 3600)
            })
            .filter_map(|p| price_leg(snap, p, source))
            .collect();
        if quotes.len() < 2 {
            continue;
        }
        let buy = quotes
            .iter()
            .min_by(|a, b| a.leg.price_usdc.total_cmp(&b.leg.price_usdc))
            .unwrap();
        let sell = quotes
            .iter()
            .max_by(|a, b| a.leg.price_usdc.total_cmp(&b.leg.price_usdc))
            .unwrap();
        if buy.leg.pool == sell.leg.pool {
            continue;
        }

        // Borrow the buy leg's quote, sell into the sell leg's quote, convert back via USDC.
        let same_quote = buy.leg.quote_mint == sell.leg.quote_mint;
        let mut fee = buy.fee + sell.fee;
        let mut swaps = 2u8;
        if !same_quote {
            if buy.leg.quote_mint != USDC {
                fee += buy.rate_fee;
                swaps += 1;
            }
            if sell.leg.quote_mint != USDC {
                fee += sell.rate_fee;
                swaps += 1;
            }
        }

        let gross_bps = (sell.leg.price_usdc / buy.leg.price_usdc - 1.0) * 1e4;
        let fee_bps = fee * 1e4;
        let net_bps = gross_bps - fee_bps;
        let class = pools[0].class;
        let min_net_bps = cfg.min_net_bps(class, market_open);
        let suspect = gross_bps > SUSPECT_GROSS_BPS;

        // Linear impact model: buying s moves A up s/kA, selling moves B down s/kB, so
        // profit(s) = s*e - s^2/2 * sum(1/k). Optimum s* = e / sum(1/k), profit* = s* e / 2.
        let e = net_bps / 1e4;
        let mut inv_k = Vec::new();
        inv_k.push(buy.depth);
        inv_k.push(sell.depth);
        if !same_quote {
            if buy.leg.quote_mint != USDC {
                inv_k.push(buy.rate_depth);
            }
            if sell.leg.quote_mint != USDC {
                inv_k.push(sell.rate_depth);
            }
        }
        let (est_size_usd, est_profit_usd) = if e > 0.0 && inv_k.iter().all(|k| k.is_some()) {
            let sum_inv: f64 = inv_k.iter().map(|k| 1.0 / k.unwrap()).sum();
            let size = (e / sum_inv).min(cfg.thresholds.max_trade_usd);
            let profit = size * e - size * size * sum_inv / 2.0;
            (Some(size), Some(profit))
        } else {
            (None, None)
        };
        let worth_it = est_profit_usd.is_none_or(|p| p >= cfg.thresholds.min_profit_usd);
        out.push(Opportunity {
            ts: Utc::now(),
            source,
            class,
            token: pools[0].token_symbol().to_string(),
            token_mint: mint.to_string(),
            buy: buy.leg.clone(),
            sell: sell.leg.clone(),
            swaps,
            gross_bps,
            fee_bps,
            net_bps,
            min_net_bps,
            us_market_open: market_open,
            actionable: !suspect && net_bps >= min_net_bps && worth_it,
            suspect,
            est_size_usd,
            est_profit_usd,
        });
    }
    out.sort_by(|a, b| b.net_bps.total_cmp(&a.net_bps));
    out
}
