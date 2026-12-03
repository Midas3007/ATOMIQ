//! Live prices for venues we don't decode on-chain (Meteora DAMM, JupLend AMM, ZeroFi,
//! Hadron, ...). For each such pool, a sell and a buy quote from Jupiter, restricted
//! to that venue and to direct routes, give an executable bid and ask through the pool:
//! mid = geometric mean, cost per leg = half the round-trip spread (venue fee + spread
//! at the probe size). A quote that Jupiter routed through a different pool of the
//! same venue is discarded. Jupiter runs the venue's own pricing code, so this is as
//! good as a decoder at the probe size; the verifier still re-quotes at real size.

use crate::config::Config;
use crate::jupiter::{Jupiter, Quote};
use crate::registry::Registry;
use anyhow::{bail, Result};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

/// Bid and ask (quote per token, UI units) from a sell and a buy quote.
pub fn bid_ask(sell: (u64, u64), buy: (u64, u64), dec_token: u8, dec_quote: u8) -> Option<(f64, f64)> {
    let t = |x: u64| x as f64 / 10f64.powi(dec_token as i32);
    let q = |x: u64| x as f64 / 10f64.powi(dec_quote as i32);
    // sell: token in, quote out. buy: quote in, token out.
    let (sell_in, sell_out) = sell;
    let (buy_in, buy_out) = buy;
    if sell_in == 0 || buy_out == 0 {
        return None;
    }
    let bid = q(sell_out) / t(sell_in);
    let ask = q(buy_in) / t(buy_out);
    (bid > 0.0 && ask > 0.0 && bid.is_finite() && ask.is_finite()).then_some((bid, ask))
}

/// (mid, half spread). A crossed quote (bid above ask, rounding only) counts as zero spread.
pub fn mid_and_half_spread(bid: f64, ask: f64) -> (f64, f64) {
    let mid = (bid * ask).sqrt();
    (mid, (ask / mid - 1.0).max(0.0))
}

fn through(q: &Quote, pool: &str) -> Result<()> {
    if q.amm_keys.len() != 1 || q.amm_keys[0] != pool {
        bail!("Jupiter routed via {:?}, not this pool", q.amm_keys);
    }
    Ok(())
}

struct Target {
    pool: String,
    label: String,
    token: String,
    quote: String,
    dec_token: u8,
    dec_quote: u8,
    token_usd: f64,
    quote_usd: f64,
    reserve_usd: f64,
}

pub async fn run(cfg: Arc<Config>, reg: Arc<Registry>, jup: Arc<Jupiter>, wake: Arc<Notify>) {
    let vq = cfg.venue_quotes.clone();
    if !vq.enabled {
        return;
    }
    let mut labels: HashMap<String, String> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_secs(vq.interval_secs.max(10)));
    loop {
        tick.tick().await;
        if labels.is_empty() {
            match jup.program_labels().await {
                Ok(l) => labels = l,
                Err(e) => {
                    tracing::warn!(error = %format_args!("{e:#}"), "Jupiter venue labels");
                    continue;
                }
            }
        }
        let targets: Vec<Target> = reg
            .pools
            .iter()
            .filter(|p| p.kind.is_none())
            .filter_map(|p| {
                let label = labels.get(p.owner.as_deref()?)?.clone();
                let token = p.token_mint.clone();
                let quote = p.quote_mint().to_string();
                Some(Target {
                    pool: p.key().clone(),
                    label,
                    dec_token: *reg.decimals.get(&token)?,
                    dec_quote: *reg.decimals.get(&quote)?,
                    token_usd: p.info.price_usd_of(&token)?,
                    quote_usd: p.info.price_usd_of(&quote)?,
                    reserve_usd: p.info.reserve_usd,
                    token,
                    quote,
                })
            })
            .collect();
        let mut priced = 0;
        for t in &targets {
            match price_one(&jup, t, vq.probe_usd).await {
                Ok((mid, half)) => {
                    let fee = reg.token_traits.get(&t.token).map_or(0.0, |x| x.transfer_fee);
                    // the round trip moved the token twice and Jupiter's amounts are net of
                    // any transfer fee; the spread engine charges that fee per leg itself
                    let cost = (half - fee).max(0.0);
                    // depth: treat CoinGecko's reserve as a constant-product pool (half on
                    // each side). Conservative for stable-curve pools, which are deeper.
                    let side = t.reserve_usd / 2.0;
                    let reserves = (side > 0.0).then(|| {
                        (
                            side / t.token_usd * 10f64.powi(t.dec_token as i32),
                            side / t.quote_usd * 10f64.powi(t.dec_quote as i32),
                        )
                    });
                    reg.set_venue_quote(&t.pool, mid, cost, reserves);
                    priced += 1;
                }
                Err(e) => {
                    tracing::debug!(pool = %t.pool, venue = %t.label, error = %format_args!("{e:#}"), "venue quote")
                }
            }
        }
        if priced > 0 {
            wake.notify_one();
        }
        tracing::info!(priced, pools = targets.len(), "venue quotes (Jupiter, pinned to pool)");
    }
}

async fn price_one(jup: &Jupiter, t: &Target, probe_usd: f64) -> Result<(f64, f64)> {
    let sell_amt = (probe_usd / t.token_usd * 10f64.powi(t.dec_token as i32)) as u64;
    let buy_amt = (probe_usd / t.quote_usd * 10f64.powi(t.dec_quote as i32)) as u64;
    let sell = jup.quote_venue(&t.token, &t.quote, sell_amt, &t.label).await?;
    through(&sell, &t.pool)?;
    let buy = jup.quote_venue(&t.quote, &t.token, buy_amt, &t.label).await?;
    through(&buy, &t.pool)?;
    let Some((bid, ask)) = bid_ask(
        (sell.in_amount, sell.out_amount),
        (buy.in_amount, buy.out_amount),
        t.dec_token,
        t.dec_quote,
    ) else {
        bail!("empty quote");
    };
    let (mid, half) = mid_and_half_spread(bid, ask);
    // a venue quote far from CoinGecko's price is more likely a broken pool than an edge
    let cg = t.token_usd / t.quote_usd;
    if (mid / cg - 1.0).abs() > 0.2 {
        bail!("venue mid {mid} is >20% from CoinGecko {cg}");
    }
    Ok((mid, half))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bid_ask_from_jupiter_amounts() {
        // JitoSOL/SOL (both 9 dp): sell 1 JitoSOL -> 1.2310 SOL; buy with 1.2320 SOL -> 1 JitoSOL
        let (bid, ask) = bid_ask((1_000_000_000, 1_231_000_000), (1_232_000_000, 1_000_000_000), 9, 9).unwrap();
        assert!((bid - 1.231).abs() < 1e-12 && (ask - 1.232).abs() < 1e-12);
        let (mid, half) = mid_and_half_spread(bid, ask);
        assert!((mid - (1.231f64 * 1.232).sqrt()).abs() < 1e-12);
        assert!((half * 1e4 - 4.06).abs() < 0.01, "{}", half * 1e4); // ~4 bps per leg
        // USDT (6) -> USDC (6) with different decimals handled
        let (bid, _) = bid_ask((500_000_000, 499_400_000), (500_000_000, 499_300_000), 6, 6).unwrap();
        assert!((bid - 0.9988).abs() < 1e-12);
        assert!(bid_ask((0, 1), (1, 1), 6, 6).is_none());
        // crossed by rounding: zero spread, not negative
        assert_eq!(mid_and_half_spread(1.0001, 1.0).1, 0.0);
    }
}
