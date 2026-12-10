//! Shared state: every pool we track, its CoinGecko metadata and its latest decoded
//! on-chain state.

use crate::coingecko::{CategoryCoin, PoolInfo};
use crate::config::AssetClass;
use crate::dex::{self, DecodedPool, DlmmBook, PoolKind, TokenTraits, USDC};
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
    /// Last time this pool's price actually changed on-chain (a trade or liquidity move).
    pub moved_at: Option<DateTime<Utc>>,
}

/// A pool whose price moved more than `jump_bps` in one on-chain update: usually a large
/// swap that just went through. Back-running trades the pool back toward its siblings.
#[derive(Debug, Clone, Serialize)]
pub struct Jump {
    pub pool: String,
    pub token_mint: String,
    pub bps: f64,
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
    /// Program that owns the pool account, once looked up.
    pub owner: Option<String>,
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
    /// Meteora DLMM pool -> executable top of book + depth from its bin arrays
    pub dlmm_books: DashMap<String, DlmmBook>,
    /// Token-2022 scaled-UI multiplier per mint (absent = plain token, multiplier 1)
    pub ui_multipliers: DashMap<String, f64>,
    /// Token-2022 transfer fee and risk flags per tracked token mint
    pub token_traits: DashMap<String, TokenTraits>,
    /// Every coin seen in a CoinGecko category, by Solana mint (price is CoinGecko's
    /// aggregate across all chains and venues). Used for the cross-issuer view.
    pub cg_coins: DashMap<String, CategoryCoin>,
    /// pools whose decode failure was already logged (log once, not every poll)
    decode_warned: DashMap<String, ()>,
    /// bumps whenever the set of pools changes (websocket task resubscribes on change)
    pub generation: AtomicU64,
    /// latest price jump per token mint (see `Jump`)
    pub jumps: DashMap<String, Jump>,
    pub jumps_total: AtomicU64,
    /// jump threshold in hundredths of a bp (0 = off); set from `[live] jump_bps`
    pub jump_centibps: AtomicU64,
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
                owner: None,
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
                    p.owner = Some(acct.owner.clone());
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

        // Token-2022 extensions of every tracked token and its other-issuer twin: scaled-UI
        // multiplier, transfer fee (per epoch) and risk flags. Re-read every refresh
        // because issuers schedule multiplier and fee changes.
        let twins = self.issuer_twins();
        let mut mmints: Vec<String> = twins
            .iter()
            .flat_map(|(x, o)| [x.clone(), o.mint.clone()])
            .chain(
                self.pools
                    .iter()
                    .filter(|p| p.role == Role::Asset)
                    .map(|p| p.token_mint.clone()),
            )
            .collect();
        mmints.sort();
        mmints.dedup();
        if !mmints.is_empty() {
            let now = Utc::now().timestamp();
            let epoch = rpc.raw("getEpochInfo", serde_json::json!([])).await?["epoch"]
                .as_u64()
                .unwrap_or(u64::MAX);
            let (_, accts) = rpc.get_multiple(&mmints).await?;
            for (m, a) in mmints.iter().zip(accts) {
                let Some(a) = a else { continue };
                if let Some(mult) = dex::decode_scaled_ui_multiplier(&a.data, now) {
                    self.ui_multipliers.insert(m.clone(), mult);
                }
                self.token_traits
                    .insert(m.clone(), dex::decode_token_traits(&a.data, epoch));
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
                    let mut decoded = decoded;
                    // AMM v4: the pool account doesn't hold the reserves; keep the last
                    // vault reading until refresh_aux brings a new one.
                    if let Some((a, b)) = p.live.as_ref().and_then(|l| l.decoded.reserves_raw) {
                        if decoded.vaults.is_some() {
                            decoded.reserves_raw = Some((a, b));
                            decoded.price_b_per_a_raw = b / a;
                        }
                    }
                    let now = Utc::now();
                    let old = p.live.as_ref().map(|l| (l.decoded.price_b_per_a_raw, l.moved_at));
                    let new_px = decoded.price_b_per_a_raw;
                    let mut moved_at = old.and_then(|(_, m)| m);
                    if let Some((old_px, _)) = old {
                        if old_px > 0.0 && new_px > 0.0 && old_px != new_px {
                            moved_at = Some(now);
                            let bps = (new_px / old_px - 1.0) * 1e4;
                            let thr = self.jump_centibps.load(Ordering::Relaxed) as f64 / 100.0;
                            if thr > 0.0 && bps.abs() >= thr && p.role == Role::Asset {
                                self.jumps_total.fetch_add(1, Ordering::Relaxed);
                                tracing::info!(pool = %addr, token = %p.token_symbol(), bps = format!("{bps:+.1}"), slot, "price jump");
                                self.jumps.insert(
                                    p.token_mint.clone(),
                                    Jump { pool: addr.to_string(), token_mint: p.token_mint.clone(), bps, slot, at: now },
                                );
                            }
                        }
                    }
                    p.live = Some(LiveState {
                        decoded,
                        fee,
                        slot,
                        at: now,
                        moved_at,
                    });
                }
            }
            Err(e) => {
                if self.decode_warned.insert(addr.to_string(), ()).is_none() {
                    tracing::warn!(pool = %addr, error = %format_args!("{e:#}"), "decode failed (not priced)");
                }
            }
        }
    }

    /// Tracked stock tokens paired with the same stock from another issuer, matched on the
    /// underlying ticker: xStocks `NVDAx` <-> Ondo `NVDAon`. Returns (tracked mint, twin).
    pub fn issuer_twins(&self) -> Vec<(String, CategoryCoin)> {
        let mut by_underlying: HashMap<String, CategoryCoin> = HashMap::new();
        for c in self.cg_coins.iter() {
            if let Some(u) = c.symbol.to_lowercase().strip_suffix("on") {
                if !u.is_empty() {
                    let e = by_underlying
                        .entry(u.to_string())
                        .or_insert_with(|| c.clone());
                    if c.volume_24h_usd > e.volume_24h_usd {
                        *e = c.clone();
                    }
                }
            }
        }
        let mut out: Vec<(String, CategoryCoin)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for p in self.pools.iter() {
            if p.role != Role::Asset
                || p.class != AssetClass::Stock
                || !seen.insert(p.token_mint.clone())
            {
                continue;
            }
            let sym = p.token_symbol().to_lowercase();
            if let Some(twin) = sym.strip_suffix('x').and_then(|u| by_underlying.get(u)) {
                out.push((p.token_mint.clone(), twin.clone()));
            }
        }
        out
    }

    /// Refresh the state that lives outside the pool accounts, in one batched call:
    /// Meteora DLMM bin arrays around each active bin (previous, current, next array,
    /// so ±70 bins at least) and Raydium AMM v4 vault balances (the reserves).
    pub async fn refresh_aux(&self, rpc: &Rpc) -> Result<()> {
        let mut dlmm: Vec<(String, i32, u16, usize)> = Vec::new();
        let mut amm: Vec<(String, usize)> = Vec::new();
        let mut addrs: Vec<String> = Vec::new();
        for p in self.pools.iter() {
            let Some(live) = p.live.as_ref() else {
                continue;
            };
            if let Some((active, step)) = live.decoded.active_bin {
                let idx = dex::dlmm_bin_array_index(active);
                dlmm.push((p.key().clone(), active, step, addrs.len()));
                for i in idx - 1..=idx + 1 {
                    addrs.push(dex::dlmm_bin_array_address(p.key(), i)?);
                }
            }
            if let Some(v) = &live.decoded.vaults {
                amm.push((p.key().clone(), addrs.len()));
                addrs.push(v.coin_vault.clone());
                addrs.push(v.pc_vault.clone());
            }
        }
        if addrs.is_empty() {
            return Ok(());
        }
        let (_, accts) = rpc.get_multiple(&addrs).await?;
        for (pool, active, step, at) in dlmm {
            let arrays: Vec<&[u8]> = accts[at..at + 3]
                .iter()
                .flatten()
                .map(|a| a.data.as_slice())
                .collect();
            match dex::dlmm_book(active, step, &arrays) {
                Some(b) => {
                    self.dlmm_books.insert(pool, b);
                }
                None => {
                    self.dlmm_books.remove(&pool);
                }
            }
        }
        // SPL token account: amount u64 at byte 64
        let amount = |a: &Option<crate::rpc::Account>| {
            a.as_ref()
                .filter(|a| a.data.len() >= 72)
                .map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap()))
        };
        for (pool, at) in amm {
            if let (Some(coin), Some(pc)) = (amount(&accts[at]), amount(&accts[at + 1])) {
                if let Some(mut p) = self.pools.get_mut(&pool) {
                    if let Some(live) = p.live.as_mut() {
                        live.decoded.set_reserves(coin, pc);
                    }
                }
            }
        }
        Ok(())
    }

    /// Live state for a pool we don't decode, from a Jupiter buy and sell quote through
    /// that pool: mid price (quote per token, UI units), cost per leg (half the
    /// round-trip spread: venue fee + spread), reserves in raw units for depth.
    pub fn set_venue_quote(&self, addr: &str, mid_ui: f64, cost: f64, reserves_raw: Option<(f64, f64)>) {
        let Some(mut p) = self.pools.get_mut(addr) else { return };
        let token = p.token_mint.clone();
        let quote = p.quote_mint().to_string();
        let (Some(dt), Some(dq)) = (self.decimals.get(&token), self.decimals.get(&quote)) else {
            return;
        };
        let raw = mid_ui * 10f64.powi(*dq as i32 - *dt as i32);
        p.live = Some(LiveState {
            decoded: DecodedPool {
                kind: PoolKind::JupiterQuote,
                mint_a: token,
                mint_b: quote,
                price_b_per_a_raw: raw,
                fee_rate: Some(cost),
                fee_config: None,
                liquidity: None,
                sqrt_price_raw: None,
                active_bin: None,
                vaults: None,
                reserves_raw,
            },
            fee: cost,
            slot: 0,
            at: Utc::now(),
            // quote-priced venues: activity is unknown on-chain, CoinGecko's tx_h1 decides
            moved_at: None,
        });
    }

    /// The size (bps) of a price jump on `token_mint` within the last `secs` seconds in one
    /// of `pools`, if any: a big swap just moved that route, so it skips the cooldowns.
    pub fn recent_jump(&self, token_mint: &str, pools: &[&str], secs: i64) -> Option<f64> {
        let j = self.jumps.get(token_mint)?;
        ((Utc::now() - j.at).num_seconds() < secs && pools.contains(&j.pool.as_str())).then_some(j.bps)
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
            dlmm_books: self
                .dlmm_books
                .iter()
                .map(|r| (r.key().clone(), *r.value()))
                .collect(),
            token_traits: self
                .token_traits
                .iter()
                .map(|r| (r.key().clone(), *r.value()))
                .collect(),
        }
    }
}

pub struct Snapshot {
    pub pools: HashMap<String, Pool>,
    pub decimals: HashMap<String, u8>,
    pub rate_pools: HashMap<String, String>,
    pub dlmm_books: HashMap<String, DlmmBook>,
    pub token_traits: HashMap<String, TokenTraits>,
}

impl Snapshot {
    /// Live mid price of `token` in units of the other side (UI units), from decoded state.
    /// For DLMM pools this is the mid between the real bid and ask bins, not the active bin.
    pub fn live_price(&self, p: &Pool, token: &str) -> Option<f64> {
        let live = p.live.as_ref()?;
        let d = &live.decoded;
        let da = *self.decimals.get(&d.mint_a)?;
        let db = *self.decimals.get(&d.mint_b)?;
        let raw = self.dlmm_book(p).map_or(d.price_b_per_a_raw, |b| b.mid_raw);
        let b_per_a = raw * 10f64.powi(da as i32 - db as i32);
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

    /// The DLMM book for this pool, only if it was built for the pool's current active bin.
    pub fn dlmm_book(&self, p: &Pool) -> Option<&DlmmBook> {
        let (active, _) = p.live.as_ref()?.decoded.active_bin?;
        self.dlmm_books
            .get(&p.info.address)
            .filter(|b| b.active_id == active)
    }

    /// Cost of trading through the pool: swap fee, plus for DLMM the half-spread between
    /// the real bid and ask bins. With no fresh book, assume a one-sided active bin
    /// (half a bin step), the conservative case.
    pub fn live_cost(&self, p: &Pool) -> Option<f64> {
        let live = p.live.as_ref()?;
        Some(match live.decoded.active_bin {
            None => live.fee,
            Some((_, step)) => {
                live.fee
                    + self
                        .dlmm_book(p)
                        .map_or(step as f64 / 20_000.0, |b| b.half_spread)
            }
        })
    }

    /// Token-2022 transfer fee of `mint` (0 for plain tokens or before it's been read).
    pub fn transfer_fee(&self, mint: &str) -> f64 {
        self.token_traits.get(mint).map_or(0.0, |t| t.transfer_fee)
    }

    /// USD notional that moves this pool's price by 1.0 (100%) under the linear
    /// approximation; divide by 100 for "USD per 1% move". None if unknown.
    pub fn depth_usd_per_frac(&self, p: &Pool, token: &str) -> Option<f64> {
        let d = &p.live.as_ref()?.decoded;
        let (quote, quote_is_b) = if token == d.mint_a {
            (&d.mint_b, true)
        } else {
            (&d.mint_a, false)
        };
        let raw = match self.dlmm_book(p) {
            // book depth is in Y (= B) raw; convert to A raw when the quote is A
            Some(b) if quote_is_b => b.depth_y_per_frac,
            Some(b) => b.depth_y_per_frac / b.mid_raw,
            None => d.depth_raw_per_frac(quote_is_b)?,
        };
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
