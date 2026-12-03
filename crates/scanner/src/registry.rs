//! Shared state: every pool we track, its CoinGecko metadata and its latest decoded
//! on-chain state.

use crate::coingecko::PoolInfo;
use crate::config::AssetClass;
use crate::dex::{self, DecodedPool, PoolKind, USDC};
use crate::rpc::Rpc;
use anyhow::Result;
use chrono::{DateTime, Utc};
use dashmap::DashMap;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Role {
    /// A pool for an asset we want to arbitrage.
    Asset,
    /// A QUOTE/USDC pool used to convert non-USDC quotes (SOL, USDT, ...) into USDC.
    Rate,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveState {
    pub decoded: DecodedPool,
    pub fee: f64,
    pub slot: u64,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pool {
    pub info: PoolInfo,
    pub class: AssetClass,
    pub role: Role,
    /// For Asset pools: the tracked token. For Rate pools: the quote being converted.
    pub token_mint: String,
    pub kind: Option<PoolKind>,
    /// Program owner looked up on-chain already (kind stays None for unsupported programs).
    pub checked: bool,
    pub live: Option<LiveState>,
}

impl Pool {
    pub fn quote_mint(&self) -> &str {
        self.info.other_side(&self.token_mint).unwrap_or(USDC)
    }
    pub fn token_symbol(&self) -> &str {
        self.info.symbol_of(&self.token_mint)
    }
    pub fn quote_symbol(&self) -> &str {
        self.info.symbol_of(self.quote_mint())
    }
}

#[derive(Default)]
pub struct Registry {
    pub pools: DashMap<String, Pool>,
    pub decimals: DashMap<String, u8>,
    pub clmm_fees: DashMap<String, f64>,
    /// quote mint -> best QUOTE/USDC pool address
    pub rate_pools: DashMap<String, String>,
    /// bumps whenever the set of pools changes (websocket task resubscribes on change)
    pub generation: AtomicU64,
}

impl Registry {
    pub fn upsert(&self, info: PoolInfo, class: AssetClass, role: Role, token_mint: &str) -> bool {
        if let Some(mut existing) = self.pools.get_mut(&info.address) {
            // refresh CoinGecko metadata; keep live state and kind
            existing.info = info;
            if role == Role::Asset {
                existing.role = Role::Asset;
                existing.class = class;
                existing.token_mint = token_mint.to_string();
            }
            return false;
        }
        self.pools.insert(
            info.address.clone(),
            Pool {
                info,
                class,
                role,
                token_mint: token_mint.to_string(),
                kind: None,
                checked: false,
                live: None,
            },
        );
        self.generation.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Addresses of pools we can decode on-chain.
    pub fn live_addresses(&self) -> Vec<String> {
        self.pools
            .iter()
            .filter(|p| p.kind.is_some())
            .map(|p| p.key().clone())
            .collect()
    }

    /// Resolve program owner -> PoolKind, mint decimals and CLMM fee configs for any
    /// pools/mints we haven't seen yet. One-off RPC cost per new pool.
    pub async fn resolve_onchain(&self, rpc: &Rpc) -> Result<()> {
        let unresolved: Vec<String> = self
            .pools
            .iter()
            .filter(|p| !p.checked)
            .map(|p| p.key().clone())
            .collect();
        if !unresolved.is_empty() {
            let (slot, accts) = rpc.get_multiple(&unresolved).await?;
            for (addr, acct) in unresolved.iter().zip(accts) {
                let Some(acct) = acct else { continue };
                let kind = PoolKind::from_owner(&acct.owner);
                if let Some(mut p) = self.pools.get_mut(addr) {
                    p.kind = kind;
                    p.checked = true;
                    if kind.is_some() {
                        // websocket task resubscribes to include it
                        self.generation.fetch_add(1, Ordering::Relaxed);
                    }
                    if kind.is_none() {
                        tracing::debug!(pool = %addr, dex = %p.info.dex_id, owner = %acct.owner, "unsupported pool program, CoinGecko price only");
                    }
                }
                if let Some(kind) = kind {
                    self.apply_account(addr, kind, &acct.data, slot);
                }
            }
        }

        // decimals for every mint we reference
        let mut mints: Vec<String> = Vec::new();
        for p in self.pools.iter() {
            for m in [&p.info.base_mint, &p.info.quote_mint] {
                if !self.decimals.contains_key(m) && !mints.contains(m) {
                    mints.push(m.clone());
                }
            }
        }
        if !mints.is_empty() {
            let (_, accts) = rpc.get_multiple(&mints).await?;
            for (m, a) in mints.iter().zip(accts) {
                if let Some(a) = a {
                    if let Ok(d) = dex::decode_mint_decimals(&a.data) {
                        self.decimals.insert(m.clone(), d);
                    }
                }
            }
        }

        // Raydium CLMM fee configs
        let configs: Vec<String> = self
            .pools
            .iter()
            .filter_map(|p| p.live.as_ref()?.decoded.fee_config.clone())
            .filter(|c| !self.clmm_fees.contains_key(c))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if !configs.is_empty() {
            let (_, accts) = rpc.get_multiple(&configs).await?;
            for (c, a) in configs.iter().zip(accts) {
                if let Some(a) = a {
                    if let Ok(fee) = dex::decode_clmm_fee(&a.data) {
                        self.clmm_fees.insert(c.clone(), fee);
                    }
                }
            }
            // backfill fees into live states
            for mut p in self.pools.iter_mut() {
                if let Some(live) = p.live.as_mut() {
                    if let Some(c) = &live.decoded.fee_config {
                        if let Some(f) = self.clmm_fees.get(c) {
                            live.fee = *f;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Decode raw account bytes into the pool's live state.
    pub fn apply_account(&self, addr: &str, kind: PoolKind, data: &[u8], slot: u64) {
        match dex::decode(kind, data) {
            Ok(decoded) => {
                let fee = decoded
                    .fee_rate
                    .or_else(|| {
                        decoded
                            .fee_config
                            .as_ref()
                            .and_then(|c| self.clmm_fees.get(c).map(|f| *f))
                    })
                    // unknown until the AmmConfig is fetched: be conservative
                    .unwrap_or(0.0025);
                if let Some(mut p) = self.pools.get_mut(addr) {
                    if p.live.as_ref().is_some_and(|l| l.slot > slot) {
                        return; // never go backwards
                    }
                    p.live = Some(LiveState {
                        decoded,
                        fee,
                        slot,
                        at: Utc::now(),
                    });
                }
            }
            Err(e) => tracing::warn!(pool = %addr, error = %e, "decode failed"),
        }
    }

    /// Lock-free copy of the state for the spread engine (avoids holding DashMap
    /// shard locks across nested lookups).
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            pools: self
                .pools
                .iter()
                .map(|p| (p.key().clone(), p.value().clone()))
                .collect(),
            decimals: self
                .decimals
                .iter()
                .map(|d| (d.key().clone(), *d.value()))
                .collect(),
            rate_pools: self
                .rate_pools
                .iter()
                .map(|r| (r.key().clone(), r.value().clone()))
                .collect(),
        }
    }
}

pub struct Snapshot {
    pub pools: HashMap<String, Pool>,
    pub decimals: HashMap<String, u8>,
    pub rate_pools: HashMap<String, String>,
}

impl Snapshot {
    /// Live mid price of `token` in units of the other side (UI units), from decoded state.
    pub fn live_price(&self, p: &Pool, token: &str) -> Option<f64> {
        let live = p.live.as_ref()?;
        let d = &live.decoded;
        let da = *self.decimals.get(&d.mint_a)?;
        let db = *self.decimals.get(&d.mint_b)?;
        let b_per_a = d.price_b_per_a(da, db);
        if !b_per_a.is_finite() || b_per_a <= 0.0 {
            return None;
        }
        if token == d.mint_a {
            Some(b_per_a)
        } else if token == d.mint_b {
            Some(1.0 / b_per_a)
        } else {
            None
        }
    }

    /// USD notional that moves this pool's price by 1.0 (100%) under the linear
    /// approximation; divide by 100 for "USD per 1% move". None if unknown (DLMM).
    pub fn depth_usd_per_frac(&self, p: &Pool, token: &str) -> Option<f64> {
        let d = &p.live.as_ref()?.decoded;
        let (quote, quote_is_b) = if token == d.mint_a {
            (&d.mint_b, true)
        } else {
            (&d.mint_a, false)
        };
        let raw = d.depth_raw_per_frac(quote_is_b)?;
        let dec = *self.decimals.get(quote)?;
        let (rate, _) = self.usdc_rate(quote, true)?;
        Some(raw / 10f64.powi(dec as i32) * rate)
    }

    /// Depth of the QUOTE/USDC conversion pool for `quote` (None for USDC itself).
    pub fn rate_depth_usd_per_frac(&self, quote: &str) -> Option<f64> {
        let p = self.pools.get(self.rate_pools.get(quote)?)?;
        self.depth_usd_per_frac(p, quote)
    }

    /// (USDC per 1 unit of `quote`, fee of the conversion pool). USDC is (1.0, 0).
    pub fn usdc_rate(&self, quote: &str, live: bool) -> Option<(f64, f64)> {
        if quote == USDC {
            return Some((1.0, 0.0));
        }
        let p = self.pools.get(self.rate_pools.get(quote)?)?;
        if live {
            let px = self.live_price(p, quote)?;
            Some((px, p.live.as_ref().map(|l| l.fee).unwrap_or(0.0025)))
        } else {
            Some((p.info.price_usd_of(quote)?, 0.0025))
        }
    }
}
