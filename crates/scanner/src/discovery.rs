//! CoinGecko-driven universe discovery: symbols -> canonical mints -> liquid pools,
//! plus QUOTE/USDC conversion pools and (optionally) trending long-tail tokens.

use crate::coingecko::{CoinGecko, PoolInfo};
use crate::config::{AssetClass, Config};
use crate::dex::{USDC, USDT, WSOL};
use crate::registry::{Registry, Role};
use anyhow::Result;
use chrono::Utc;
use std::collections::{BTreeSet, HashMap};

/// Majors we never treat as the "asset" when scanning trending pools.
const BASE_ASSETS: &[&str] = &[USDC, USDT, WSOL];

/// Quotes a flash-loan route can start/end in. Pools quoted in anything else
/// (e.g. NVDAx/SPCXx, JitoSOL/JTO) are skipped: no liquid way back to USDC.
fn routable_quote(mint: &str, cfg: &Config) -> bool {
    BASE_ASSETS.contains(&mint) || cfg.filters.extra_quote_mints.iter().any(|m| m == mint)
}

fn liquid(p: &PoolInfo, cfg: &Config) -> bool {
    p.reserve_usd >= cfg.filters.min_reserve_usd
        && p.volume_24h_usd >= cfg.filters.min_volume_24h_usd
}

/// Pick the mint behind `symbol` with the most 24h volume across search results.
/// Copycats reuse popular symbols, and some report absurd `reserve_in_usd` values
/// (seen live: a fake EURC pool claiming $430M of liquidity while the token had $50).
/// Volume costs real fees to fake, so it's the safer signal. Pin mints in config anyway.
pub fn canonical_mint(symbol: &str, results: &[PoolInfo]) -> Option<(String, f64)> {
    let mut by_mint: HashMap<String, f64> = HashMap::new();
    for p in results {
        if p.base_symbol.eq_ignore_ascii_case(symbol) {
            *by_mint.entry(p.base_mint.clone()).or_default() += p.volume_24h_usd;
        }
        if p.quote_symbol.eq_ignore_ascii_case(symbol) {
            *by_mint.entry(p.quote_mint.clone()).or_default() += p.volume_24h_usd;
        }
    }
    by_mint.into_iter().max_by(|a, b| a.1.total_cmp(&b.1))
}

pub struct Discovery<'a> {
    pub cfg: &'a Config,
    pub cg: &'a CoinGecko,
    pub reg: &'a Registry,
    /// symbol -> resolved mint, cached across refreshes
    pub resolved: HashMap<String, String>,
}

impl<'a> Discovery<'a> {
    pub fn new(cfg: &'a Config, cg: &'a CoinGecko, reg: &'a Registry) -> Self {
        Self {
            cfg,
            cg,
            reg,
            resolved: HashMap::new(),
        }
    }

    pub async fn refresh(&mut self) -> Result<usize> {
        let mut targets: Vec<(AssetClass, String)> = Vec::new();

        for group in &self.cfg.universe {
            for m in &group.mints {
                targets.push((group.class, m.clone()));
            }
            let mut symbols: Vec<&String> = group.symbols.iter().collect();
            for cat in &group.reference_categories {
                match self.cg.category_solana_coins(cat).await {
                    Ok(c) => {
                        tracing::info!(category = %cat, solana_coins = c.len(), "reference category loaded");
                        for coin in c {
                            self.reg.cg_coins.insert(coin.mint.clone(), coin);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(category = %cat, error = %format_args!("{e:#}"), "reference category fetch failed")
                    }
                }
            }
            if !group.categories.is_empty() {
                let mut coins = Vec::new();
                let mut loaded = 0;
                for cat in &group.categories {
                    match self.cg.category_solana_coins(cat).await {
                        Ok(c) => {
                            tracing::info!(category = %cat, solana_coins = c.len(), "category loaded");
                            for coin in &c {
                                self.reg.cg_coins.insert(coin.mint.clone(), coin.clone());
                            }
                            coins.extend(c);
                            loaded += 1;
                        }
                        Err(e) => {
                            tracing::warn!(category = %cat, error = %format_args!("{e:#}"), "category fetch failed")
                        }
                    }
                }
                if loaded == 0 && !group.fallback_symbols.is_empty() {
                    tracing::warn!(
                        class = group.class.as_str(),
                        n = group.fallback_symbols.len(),
                        "categories unavailable; using fallback_symbols"
                    );
                    symbols.extend(group.fallback_symbols.iter());
                }
                coins.sort_by(|a, b| b.volume_24h_usd.total_cmp(&a.volume_24h_usd));
                let mut taken = BTreeSet::new();
                for c in coins {
                    if taken.len() >= group.top_n {
                        break;
                    }
                    if c.volume_24h_usd < group.min_coin_volume_usd || !taken.insert(c.mint.clone())
                    {
                        continue;
                    }
                    targets.push((group.class, c.mint));
                }
            }
            for sym in symbols {
                if let Some(m) = self.resolved.get(sym) {
                    targets.push((group.class, m.clone()));
                    continue;
                }
                match self.cg.search_pools(sym).await {
                    Ok(results) => match canonical_mint(sym, &results) {
                        Some((mint, liq)) => {
                            tracing::info!(symbol = %sym, %mint, volume_24h_usd = liq as u64, class = group.class.as_str(), "resolved symbol");
                            self.resolved.insert(sym.clone(), mint.clone());
                            targets.push((group.class, mint));
                        }
                        None => tracing::warn!(symbol = %sym, "no pools found for symbol"),
                    },
                    Err(e) => {
                        tracing::warn!(symbol = %sym, error = %format_args!("{e:#}"), "search failed")
                    }
                }
            }
        }

        if self.cfg.trending.enabled {
            match self.trending_targets().await {
                Ok(t) => targets.extend(t),
                Err(e) => tracing::warn!(error = %format_args!("{e:#}"), "trending fetch failed"),
            }
        }

        let mut added = 0;
        let mut quotes: BTreeSet<String> = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for (class, mint) in targets {
            if !seen.insert(mint.clone()) {
                continue;
            }
            let pools = match self.cg.token_pools(&mint).await {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(%mint, error = %format_args!("{e:#}"), "token pools failed");
                    continue;
                }
            };
            let mut kept: Vec<PoolInfo> = pools
                .into_iter()
                .filter(|p| {
                    liquid(p, self.cfg)
                        && p.other_side(&mint)
                            .is_some_and(|q| routable_quote(q, self.cfg))
                })
                .collect();
            kept.sort_by(|a, b| b.reserve_usd.total_cmp(&a.reserve_usd));
            kept.truncate(self.cfg.filters.max_pools_per_token);
            if kept.len() < 2 {
                tracing::debug!(%mint, "fewer than 2 liquid pools, nothing to arbitrage");
            }
            for p in kept {
                if let Some(q) = p.other_side(&mint) {
                    if q != USDC {
                        quotes.insert(q.to_string());
                    }
                }
                if self.reg.upsert(p, class, Role::Asset, &mint) {
                    added += 1;
                }
            }
        }

        // QUOTE/USDC conversion pools for triangular routes (e.g. NVDAx/SOL vs NVDAx/USDC)
        for q in quotes {
            if self.reg.rate_pools.contains_key(&q) {
                continue;
            }
            match self.cg.token_pools(&q).await {
                Ok(pools) => {
                    let best = pools
                        .into_iter()
                        .filter(|p| p.other_side(&q) == Some(USDC))
                        .max_by(|a, b| a.reserve_usd.total_cmp(&b.reserve_usd));
                    if let Some(best) = best {
                        let addr = best.address.clone();
                        if self.reg.upsert(best, AssetClass::Alt, Role::Rate, &q) {
                            added += 1;
                        }
                        self.reg.rate_pools.insert(q.clone(), addr);
                    }
                }
                Err(e) => {
                    tracing::warn!(quote = %q, error = %format_args!("{e:#}"), "rate pool lookup failed")
                }
            }
        }
        Ok(added)
    }

    async fn trending_targets(&self) -> Result<Vec<(AssetClass, String)>> {
        let t = &self.cfg.trending;
        let now = Utc::now();
        let mut out = Vec::new();
        for p in self.cg.trending_pools().await? {
            if out.len() >= t.max_tokens {
                break;
            }
            let age_h = p
                .created_at
                .map(|c| (now - c).num_minutes() as f64 / 60.0)
                .unwrap_or(0.0);
            if p.reserve_usd < t.min_reserve_usd || age_h < t.min_age_hours {
                continue;
            }
            let mint = if BASE_ASSETS.contains(&p.base_mint.as_str()) {
                p.quote_mint.clone()
            } else {
                p.base_mint.clone()
            };
            if BASE_ASSETS.contains(&mint.as_str()) {
                continue;
            }
            tracing::info!(pool = %p.name, %mint, age_h = age_h as u64, "trending long-tail candidate");
            out.push((AssetClass::Longtail, mint));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(base_sym: &str, base: &str, reserve: f64, volume: f64) -> PoolInfo {
        PoolInfo {
            address: format!("pool-{base}-{reserve}"),
            name: format!("{base_sym} / USDC"),
            dex_id: "orca".into(),
            base_mint: base.into(),
            quote_mint: USDC.into(),
            base_symbol: base_sym.into(),
            quote_symbol: "USDC".into(),
            base_price_usd: Some(1.0),
            quote_price_usd: Some(1.0),
            reserve_usd: reserve,
            volume_24h_usd: volume,
            created_at: None,
            tx_h1: None,
        }
    }

    #[test]
    fn canonical_mint_ignores_fake_reserves() {
        // modelled on the live EURC copycat: huge reported reserve, little volume
        let results = vec![
            pool("EURC", "FAKE", 430_000_000.0, 157_000.0),
            pool("EURC", "REAL", 300_000.0, 1_500_000.0),
            pool("EURC", "REAL", 20_000.0, 700_000.0),
            pool("TSLAx", "TSLA", 5_000_000.0, 9_000_000.0),
        ];
        assert_eq!(canonical_mint("EURC", &results).unwrap().0, "REAL");
    }
}
