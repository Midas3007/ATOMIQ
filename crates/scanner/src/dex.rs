//! Zero-dependency decoders for the concentrated-liquidity pools where most
//! tokenized-stock / FX / alt liquidity sits on Solana.
//!
//! Every offset here was checked against live mainnet accounts on 2026-12-03
//! (NVDAx/USDC pools, fixtures in `tests/fixtures/pools.json`) by comparing the
//! decoded price with CoinGecko's. Re-run `longtail verify-pool <addr>` after any
//! program upgrade.
//!
//! Prices come out as *mid* prices (token B per token A, raw base units). Pool-vs-pool
//! comparisons in raw units are immune to Token-2022 "scaled UI amount" multipliers,
//! because both pools hold the same raw token. Only comparisons against a USD
//! reference (CoinGecko) need the multiplier; see `registry::Pool::ui_price`.

use anyhow::{bail, Result};
use serde::Serialize;

pub const RAYDIUM_CLMM: &str = "CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK";
pub const ORCA_WHIRLPOOL: &str = "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc";
pub const METEORA_DLMM: &str = "LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo";
/// Raydium CLMM forks with byte-identical PoolState and AmmConfig layouts (same Anchor
/// discriminators, 1,544-byte pool), verified on mainnet: Byreal and PancakeSwap v3 Solana.
pub const BYREAL_CLMM: &str = "REALQqNEomY6cQGZJUGwywTBD2UmDT32rZcNnfxQ5N2";
pub const PANCAKESWAP_V3: &str = "HpNfyc2Saw7RKkQd8nEL4khUcuPhQ7WwY1B2qjx8jxFq";
pub const RAYDIUM_AMM_V4: &str = "675kPX9MHTjS2zt1qfr1NYHuzeLXfQM9H24wFSUt1Mp8";

pub const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
pub const WSOL: &str = "So11111111111111111111111111111111111111112";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PoolKind {
    RaydiumClmm,
    OrcaWhirlpool,
    MeteoraDlmm,
    /// Constant-product AMM; reserves live in two SPL vault accounts.
    RaydiumAmmV4,
    /// A venue we don't decode (Meteora DAMM, JupLend AMM, ZeroFi, Hadron, ...), priced
    /// from a buy and a sell Jupiter quote pinned to that one pool. Never an account owner.
    JupiterQuote,
}

impl PoolKind {
    pub fn from_owner(owner: &str) -> Option<Self> {
        match owner {
            RAYDIUM_CLMM | BYREAL_CLMM | PANCAKESWAP_V3 => Some(Self::RaydiumClmm),
            ORCA_WHIRLPOOL => Some(Self::OrcaWhirlpool),
            METEORA_DLMM => Some(Self::MeteoraDlmm),
            RAYDIUM_AMM_V4 => Some(Self::RaydiumAmmV4),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DecodedPool {
    pub kind: PoolKind,
    pub mint_a: String,
    pub mint_b: String,
    /// Mid price of A in units of B, *raw* base units (no decimals applied).
    pub price_b_per_a_raw: f64,
    /// Swap fee as a fraction (0.0025 = 25 bps) when it lives in the pool account itself.
    pub fee_rate: Option<f64>,
    /// Raydium CLMM keeps its fee in a separate AmmConfig account.
    pub fee_config: Option<String>,
    /// Active in-range liquidity L and raw sqrt price (CLMM / Whirlpool). Used to
    /// estimate how much size a pool absorbs per % of price move. None for DLMM,
    /// whose depth lives in separate bin-array accounts.
    pub liquidity: Option<u128>,
    pub sqrt_price_raw: Option<f64>,
    /// Meteora DLMM: (active bin id, bin step in bps). Depth and the real bid/ask live in
    /// separate bin-array accounts, see [`dlmm_book`].
    pub active_bin: Option<(i32, u16)>,
    /// Raydium AMM v4: where the reserves live. Price and depth are filled in from the
    /// vault balances by [`DecodedPool::set_reserves`].
    pub vaults: Option<AmmVaults>,
    /// (reserve A, reserve B) in raw units, net of pending PnL (constant-product pools).
    pub reserves_raw: Option<(f64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AmmVaults {
    pub coin_vault: String,
    pub pc_vault: String,
    /// Fees owed to the protocol still sitting in the vaults (not tradable liquidity).
    pub pnl_coin: u64,
    pub pnl_pc: u64,
}

impl DecodedPool {
    /// Quote notional (raw units of the quote mint) needed to move the price by a
    /// fraction `1.0` under a linear approximation, within the current tick range:
    /// dy = L * d(sqrtP) ~ L * sqrtP * x/2  (quote = B),  dx = L * d(1/sqrtP) ~ L/sqrtP * x/2 (quote = A).
    pub fn depth_raw_per_frac(&self, quote_is_b: bool) -> Option<f64> {
        // constant product: dy/y = dP/(2P) for a small move, so quote per fraction = y/2
        if let Some((a, b)) = self.reserves_raw {
            return Some(if quote_is_b { b / 2.0 } else { a / 2.0 });
        }
        let l = self.liquidity? as f64;
        let s = self.sqrt_price_raw?;
        if l <= 0.0 || s <= 0.0 {
            return None;
        }
        Some(if quote_is_b { l * s / 2.0 } else { l / s / 2.0 })
    }

    /// Fill price and reserves of a constant-product pool from its vault balances.
    pub fn set_reserves(&mut self, coin_balance: u64, pc_balance: u64) {
        let Some(v) = &self.vaults else { return };
        let a = coin_balance.saturating_sub(v.pnl_coin) as f64;
        let b = pc_balance.saturating_sub(v.pnl_pc) as f64;
        if a > 0.0 && b > 0.0 {
            self.reserves_raw = Some((a, b));
            self.price_b_per_a_raw = b / a;
        }
    }

    /// Price of A in B with decimals applied (UI units).
    pub fn price_b_per_a(&self, dec_a: u8, dec_b: u8) -> f64 {
        self.price_b_per_a_raw * 10f64.powi(dec_a as i32 - dec_b as i32)
    }
}

fn pubkey_at(d: &[u8], off: usize) -> String {
    bs58::encode(&d[off..off + 32]).into_string()
}
fn u16_at(d: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(d[off..off + 2].try_into().unwrap())
}
fn u64_at(d: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(d[off..off + 8].try_into().unwrap())
}
fn u32_at(d: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(d[off..off + 4].try_into().unwrap())
}
fn i32_at(d: &[u8], off: usize) -> i32 {
    i32::from_le_bytes(d[off..off + 4].try_into().unwrap())
}
fn u128_at(d: &[u8], off: usize) -> u128 {
    u128::from_le_bytes(d[off..off + 16].try_into().unwrap())
}

const TWO_64: f64 = 18_446_744_073_709_551_616.0;

pub fn decode(kind: PoolKind, d: &[u8]) -> Result<DecodedPool> {
    match kind {
        PoolKind::JupiterQuote => bail!("venue-quoted pools have no account layout"),
        // PoolState: disc(8) bump(1) amm_config(32) owner(32) mint0(32) mint1(32)
        //   vault0(32) vault1(32) observation(32) dec0(1) dec1(1) tick_spacing(2)
        //   liquidity(16) sqrt_price_x64(16) ...
        PoolKind::RaydiumClmm => {
            if d.len() < 269 {
                bail!("raydium clmm account too short: {}", d.len());
            }
            let sqrt = u128_at(d, 253) as f64 / TWO_64;
            Ok(DecodedPool {
                kind,
                mint_a: pubkey_at(d, 73),
                mint_b: pubkey_at(d, 105),
                price_b_per_a_raw: sqrt * sqrt,
                fee_rate: None,
                fee_config: Some(pubkey_at(d, 9)),
                liquidity: Some(u128_at(d, 237)),
                sqrt_price_raw: Some(sqrt),
                active_bin: None,
                vaults: None,
                reserves_raw: None,
            })
        }
        // Whirlpool: disc(8) config(32) bump(1) tick_spacing(2) tick_spacing_seed(2)
        //   fee_rate(2) protocol_fee_rate(2) liquidity(16) sqrt_price(16) tick(4)
        //   proto_fee_a(8) proto_fee_b(8) mint_a(32) vault_a(32) fee_growth_a(16) mint_b(32)
        PoolKind::OrcaWhirlpool => {
            if d.len() < 213 {
                bail!("whirlpool account too short: {}", d.len());
            }
            let sqrt = u128_at(d, 65) as f64 / TWO_64;
            Ok(DecodedPool {
                kind,
                mint_a: pubkey_at(d, 101),
                mint_b: pubkey_at(d, 181),
                price_b_per_a_raw: sqrt * sqrt,
                fee_rate: Some(u16_at(d, 45) as f64 / 1_000_000.0),
                fee_config: None,
                liquidity: Some(u128_at(d, 49)),
                sqrt_price_raw: Some(sqrt),
                active_bin: None,
                vaults: None,
                reserves_raw: None,
            })
        }
        // LbPair: disc(8) StaticParameters(32: base_factor u16 @8 ... base_fee_power_factor u8 @38)
        //   VariableParameters(32) bump(1) bin_step_seed(2) pair_type(1) active_id i32 @76
        //   bin_step u16 @80 status(1) ... token_x_mint @88 token_y_mint @120
        // Raydium AMM v4 AmmInfo (752 bytes, all u64 up to 336): status @0, coin/pc decimals
        // @32/@40, swap fee numerator/denominator @176/@184, need_take_pnl coin/pc @192/@200;
        // then pubkeys: coin vault @336, pc vault @368, coin mint @400, pc mint @432.
        // Only status 6 (SwapOnly, no order book) is priced: with an order book part of the
        // liquidity sits in OpenBook orders and the vaults alone would misprice it.
        PoolKind::RaydiumAmmV4 => {
            if d.len() < 464 {
                bail!("raydium amm v4 account too short: {}", d.len());
            }
            let status = u64_at(d, 0);
            if status != 6 {
                bail!("raydium amm v4 status {status} (only SwapOnly pools are priced)");
            }
            let (num, den) = (u64_at(d, 176), u64_at(d, 184));
            Ok(DecodedPool {
                kind,
                mint_a: pubkey_at(d, 400),
                mint_b: pubkey_at(d, 432),
                price_b_per_a_raw: f64::NAN, // until the vault balances are read
                fee_rate: (den > 0).then(|| num as f64 / den as f64),
                fee_config: None,
                liquidity: None,
                sqrt_price_raw: None,
                active_bin: None,
                vaults: Some(AmmVaults {
                    coin_vault: pubkey_at(d, 336),
                    pc_vault: pubkey_at(d, 368),
                    pnl_coin: u64_at(d, 192),
                    pnl_pc: u64_at(d, 200),
                }),
                reserves_raw: None,
            })
        }
        PoolKind::MeteoraDlmm => {
            if d.len() < 152 {
                bail!("dlmm account too short: {}", d.len());
            }
            let bin_step = u16_at(d, 80);
            let active_id = i32_at(d, 76);
            let base_factor = u16_at(d, 8) as f64;
            // StaticParameters @8: base_factor u16 @8, filter u16, decay u16, reduction u16,
            // variable_fee_control u32 @16, max_volatility_accumulator u32 @20, min/max bin
            // i32 @24/@28, protocol_share u16 @32, base_fee_power_factor u8 @34.
            // VariableParameters @40: volatility_accumulator u32 @40.
            let power = d[34] as i32;
            let base_fee = base_factor * bin_step as f64 * 10.0 * 10f64.powi(power) / 1e9;
            // Variable fee at the last swap's volatility: it only decays from there unless
            // the price moves, so this is a mild over-estimate (the safe side).
            let vfc = u32_at(d, 16) as f64;
            let vol = (u32_at(d, 40).min(u32_at(d, 20))) as f64;
            let variable_fee = ((vol * bin_step as f64).powi(2) * vfc / 1e11).ceil() / 1e9;
            let total_fee = (base_fee + variable_fee).min(0.1);
            Ok(DecodedPool {
                kind,
                mint_a: pubkey_at(d, 88),
                mint_b: pubkey_at(d, 120),
                price_b_per_a_raw: (1.0 + bin_step as f64 / 10_000.0).powi(active_id),
                fee_rate: Some(total_fee),
                fee_config: None,
                liquidity: None,
                sqrt_price_raw: None,
                active_bin: Some((active_id, bin_step)),
                vaults: None,
                reserves_raw: None,
            })
        }
    }
}

/// Raydium CLMM AmmConfig: disc(8) bump(1) index(2) owner(32) protocol_fee_rate u32 @43
/// trade_fee_rate u32 @47 (denominator 1e6).
pub fn decode_clmm_fee(d: &[u8]) -> Result<f64> {
    if d.len() < 51 {
        bail!("amm config too short: {}", d.len());
    }
    Ok(u32_at(d, 47) as f64 / 1_000_000.0)
}

/// Token-2022 mint extensions: base mint padded to 165 bytes, account type (1 = mint) at
/// 165, then TLV entries `[type u16][len u16][data]`. Returns the data of extension `ty`.
fn token2022_extension(d: &[u8], ty: u16) -> Option<&[u8]> {
    if d.len() <= 166 || d[165] != 1 {
        return None;
    }
    let mut o = 166;
    while o + 4 <= d.len() {
        let t = u16_at(d, o);
        let len = u16_at(d, o + 2) as usize;
        if t == 0 || o + 4 + len > d.len() {
            return None;
        }
        if t == ty {
            return Some(&d[o + 4..o + 4 + len]);
        }
        o += 4 + len;
    }
    None
}

/// Token-2022 ScaledUiAmount multiplier (xStocks, Ondo Global Markets): wallets show
/// raw × multiplier, which equals shares, so price per share = raw price / multiplier.
/// ScaledUiAmountConfig (type 25): authority(32), multiplier f64,
/// new_multiplier_effective_timestamp i64, new_multiplier f64.
/// Returns None for mints without the extension (plain SPL tokens).
pub fn decode_scaled_ui_multiplier(d: &[u8], now_unix: i64) -> Option<f64> {
    let e = token2022_extension(d, 25).filter(|e| e.len() >= 56)?;
    let mult = f64::from_le_bytes(e[32..40].try_into().ok()?);
    let ts = i64::from_le_bytes(e[40..48].try_into().ok()?);
    let new = f64::from_le_bytes(e[48..56].try_into().ok()?);
    let m = if now_unix >= ts { new } else { mult };
    (m.is_finite() && m > 0.0).then_some(m)
}

/// Token-level properties that change what a trade really costs or risks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct TokenTraits {
    /// Token-2022 transfer fee as a fraction, charged on every transfer of the token
    /// (each swap leg that moves it). Pool fees don't include it.
    pub transfer_fee: f64,
    /// An authority can move or burn any holder's tokens.
    pub permanent_delegate: bool,
    /// Transfers call an external program (can block or tax transfers).
    pub transfer_hook: bool,
}

/// TransferFeeConfig (type 1): config authority(32), withdraw authority(32), withheld u64,
/// older TransferFee {epoch u64, maximum_fee u64, basis_points u16} @72, newer @90.
/// The newer fee applies from its epoch on. PermanentDelegate is type 12; TransferHook is
/// type 14 (authority(32), program_id(32); an all-zero program id means no hook).
pub fn decode_token_traits(d: &[u8], epoch: u64) -> TokenTraits {
    let transfer_fee = token2022_extension(d, 1)
        .filter(|e| e.len() >= 108)
        .map(|e| {
            let fee_at = |o: usize| {
                let ep = u64::from_le_bytes(e[o..o + 8].try_into().unwrap());
                let bps = u16::from_le_bytes(e[o + 16..o + 18].try_into().unwrap());
                (ep, bps as f64 / 10_000.0)
            };
            let (_, older) = fee_at(72);
            let (newer_epoch, newer) = fee_at(90);
            if epoch >= newer_epoch {
                newer
            } else {
                older
            }
        })
        .unwrap_or(0.0);
    TokenTraits {
        transfer_fee,
        permanent_delegate: token2022_extension(d, 12).is_some(),
        transfer_hook: token2022_extension(d, 14)
            .is_some_and(|e| e.len() >= 64 && e[32..64].iter().any(|b| *b != 0)),
    }
}

/// SPL Token / Token-2022 mint: decimals live at byte 44 in both programs.
pub fn decode_mint_decimals(d: &[u8]) -> Result<u8> {
    if d.len() < 45 {
        bail!("mint account too short: {}", d.len());
    }
    Ok(d[44])
}

// ---------------------------------------------------------------------------------------
// Meteora DLMM bin arrays
// ---------------------------------------------------------------------------------------

pub const DLMM_BINS_PER_ARRAY: i64 = 70;
const BIN_ARRAY_HEADER: usize = 56; // disc 8 · index i64 @8 · version u8 @16 · pad 7 · lb_pair @24
const BIN_SIZE: usize = 144; // amount_x u64 @0 · amount_y u64 @8 · price u128 (Q64) @16 · ...

/// Which bin array holds `bin_id` (floor division, so bin -1 is in array -1).
pub fn dlmm_bin_array_index(bin_id: i32) -> i64 {
    (bin_id as i64).div_euclid(DLMM_BINS_PER_ARRAY)
}

/// PDA of a bin array: seeds ["bin_array", lb_pair, index as i64 LE].
pub fn dlmm_bin_array_address(lb_pair: &str, index: i64) -> Result<String> {
    use std::str::FromStr;
    let program = solana_sdk::pubkey::Pubkey::from_str(METEORA_DLMM)?;
    let pair = solana_sdk::pubkey::Pubkey::from_str(lb_pair)?;
    let (pda, _) = solana_sdk::pubkey::Pubkey::find_program_address(
        &[b"bin_array", pair.as_ref(), &index.to_le_bytes()],
        &program,
    );
    Ok(pda.to_string())
}

/// The executable top of a DLMM book. Inside a bin the price is fixed, so the real ask is
/// the first bin at or above the active one that still holds token X, and the real bid the
/// first bin at or below that holds token Y. When the active bin is one-sided, the ask
/// and bid are a whole bin apart, and pricing the pool at the active bin would invent an
/// edge of up to one bin step.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct DlmmBook {
    pub active_id: i32,
    pub bid_bin: i32,
    pub ask_bin: i32,
    /// Raw price (Y per X) halfway between bid and ask (geometric).
    pub mid_raw: f64,
    /// ask/mid - 1: what crossing the book costs on top of the swap fee.
    pub half_spread: f64,
    /// Y raw units absorbed per fractional price move (the thinner of the two sides),
    /// comparable to [`DecodedPool::depth_raw_per_frac`] for CLMMs.
    pub depth_y_per_frac: f64,
}

/// Build the book from the bin arrays around the active bin (any order; non-arrays ignored).
pub fn dlmm_book(active_id: i32, bin_step: u16, arrays: &[&[u8]]) -> Option<DlmmBook> {
    let step = bin_step as f64 / 10_000.0;
    let price = |b: i32| (1.0 + step).powi(b);
    let mut bins: std::collections::HashMap<i32, (f64, f64)> = Default::default();
    for d in arrays {
        if d.len() < BIN_ARRAY_HEADER + DLMM_BINS_PER_ARRAY as usize * BIN_SIZE {
            continue;
        }
        let index = i64::from_le_bytes(d[8..16].try_into().ok()?);
        for i in 0..DLMM_BINS_PER_ARRAY as usize {
            let o = BIN_ARRAY_HEADER + i * BIN_SIZE;
            let x = u64::from_le_bytes(d[o..o + 8].try_into().ok()?) as f64;
            let y = u64::from_le_bytes(d[o + 8..o + 16].try_into().ok()?) as f64;
            bins.insert((index * DLMM_BINS_PER_ARRAY + i as i64) as i32, (x, y));
        }
    }
    // Ignore dust: a bin counts only if it holds at least 0.1% of the largest bin's value.
    let value = |b: i32, (x, y): (f64, f64)| x * price(b) + y;
    let biggest = bins.iter().map(|(b, v)| value(*b, *v)).fold(0.0, f64::max);
    if biggest <= 0.0 {
        return None;
    }
    let dust = biggest * 1e-3;
    let ask_bin = (active_id..active_id + 140)
        .take_while(|b| bins.contains_key(b))
        .find(|b| bins[b].0 * price(*b) >= dust)?;
    let bid_bin = (active_id - 140..=active_id)
        .rev()
        .take_while(|b| bins.contains_key(b))
        .find(|b| bins[b].1 >= dust)?;
    if bid_bin > ask_bin {
        return None;
    }
    let mid_raw = (price(bid_bin) * price(ask_bin)).sqrt();
    // Liquidity a 1% move crosses on each side, in Y raw, divided by the move it covers.
    let n = ((1.01f64).ln() / (1.0 + step).ln()).ceil().max(1.0) as i32;
    let side = |bins_iter: Vec<i32>, f: &dyn Fn(i32, (f64, f64)) -> f64| -> Option<f64> {
        let present: Vec<i32> = bins_iter
            .into_iter()
            .take_while(|b| bins.contains_key(b))
            .collect();
        if present.is_empty() {
            return None;
        }
        let total: f64 = present.iter().map(|b| f(*b, bins[b])).sum();
        Some(total / ((1.0 + step).powi(present.len() as i32) - 1.0))
    };
    let ask = side((ask_bin..ask_bin + n).collect(), &|b, (x, _)| x * price(b))?;
    let bid = side((bid_bin - n + 1..=bid_bin).rev().collect(), &|_, (_, y)| y)?;
    Some(DlmmBook {
        active_id,
        bid_bin,
        ask_bin,
        mid_raw,
        half_spread: price(ask_bin) / mid_raw - 1.0,
        depth_y_per_frac: ask.min(bid),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use serde_json::Value;

    const NVDAX: &str = "Xsc9qvGR1efVDFGLrVsmkzv3qi45LTBjeUKSPmx9qEh";

    fn fixture(name: &str) -> (String, Vec<u8>) {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/pools.json")).unwrap();
        let f = &v[name];
        let data = base64::engine::general_purpose::STANDARD
            .decode(f["data_b64"].as_str().unwrap())
            .unwrap();
        (f["owner"].as_str().unwrap().to_string(), data)
    }

    // Snapshots taken 2026-12-03 while CoinGecko showed NVDAx ≈ $152.5–152.7.
    fn assert_nvdax_usdc(name: &str, expect_kind: PoolKind, fee_bps: Option<f64>) {
        let (owner, data) = fixture(name);
        let kind = PoolKind::from_owner(&owner).expect("known owner");
        assert_eq!(kind, expect_kind);
        let d = decode(kind, &data).unwrap();
        assert_eq!(d.mint_a, NVDAX);
        assert_eq!(d.mint_b, USDC);
        let px = d.price_b_per_a(8, 6); // NVDAx 8 decimals, USDC 6
        assert!((150.0..156.0).contains(&px), "{name}: price {px}");
        if let Some(bps) = fee_bps {
            assert!(
                (d.fee_rate.unwrap() * 1e4 - bps).abs() < 1e-6,
                "{name}: fee"
            );
        }
    }

    #[test]
    fn decodes_raydium_clmm() {
        assert_nvdax_usdc("raydium_clmm_nvdax_usdc", PoolKind::RaydiumClmm, None);
        let (_, cfg) = fixture("raydium_clmm_config");
        assert!((decode_clmm_fee(&cfg).unwrap() * 1e4 - 10.0).abs() < 1e-9);
    }

    #[test]
    fn decodes_orca_whirlpool() {
        assert_nvdax_usdc("orca_nvdax_usdc", PoolKind::OrcaWhirlpool, Some(2.0));
    }

    #[test]
    fn decodes_meteora_dlmm() {
        // 2.0 bps base + 0.05646 bps variable (volatility accumulator 11880 at bin step 10)
        assert_nvdax_usdc(
            "meteora_dlmm_nvdax_usdc",
            PoolKind::MeteoraDlmm,
            Some(2.05646),
        );
    }

    #[test]
    fn depth_matches_pool_size() {
        // $2.6M Raydium pool vs $262k Orca pool: ~$60k vs ~$6.4k USDC per 1% move
        let usdc_per_pct = |name: &str| {
            let (owner, data) = fixture(name);
            let d = decode(PoolKind::from_owner(&owner).unwrap(), &data).unwrap();
            d.depth_raw_per_frac(true).unwrap() / 1e6 * 0.01
        };
        let ray = usdc_per_pct("raydium_clmm_nvdax_usdc");
        let orca = usdc_per_pct("orca_nvdax_usdc");
        assert!((40_000.0..90_000.0).contains(&ray), "raydium {ray}");
        assert!((4_000.0..10_000.0).contains(&orca), "orca {orca}");
    }

    #[test]
    fn rejects_short_accounts() {
        assert!(decode(PoolKind::RaydiumClmm, &[0u8; 100]).is_err());
        assert!(decode(PoolKind::OrcaWhirlpool, &[0u8; 100]).is_err());
        assert!(decode(PoolKind::MeteoraDlmm, &[0u8; 100]).is_err());
    }

    #[test]
    fn dlmm_bin_array_pda_matches_mainnet() {
        // index -2 of the JUP/USDC pool, as returned by getProgramAccounts
        assert_eq!(dlmm_bin_array_index(-77), -2);
        assert_eq!(dlmm_bin_array_index(-1), -1);
        assert_eq!(dlmm_bin_array_index(69), 0);
        assert_eq!(
            dlmm_bin_array_address("AUgbdzNob9S8MiVHm4Qruqz3VsZGoqtMZnSzv45juDbL", -2).unwrap(),
            "8Uxe8NSv4eWhJCPBewAHcYFPX5sJSfcNFjAn3vgp7jNS"
        );
    }

    fn synthetic_array(index: i64, bins: &[(i32, u64, u64)]) -> Vec<u8> {
        let mut d = vec![0u8; BIN_ARRAY_HEADER + DLMM_BINS_PER_ARRAY as usize * BIN_SIZE];
        d[8..16].copy_from_slice(&index.to_le_bytes());
        for &(b, x, y) in bins {
            let o = BIN_ARRAY_HEADER + (b as i64 - index * DLMM_BINS_PER_ARRAY) as usize * BIN_SIZE;
            d[o..o + 8].copy_from_slice(&x.to_le_bytes());
            d[o + 8..o + 16].copy_from_slice(&y.to_le_bytes());
        }
        d
    }

    #[test]
    fn dlmm_book_two_sided_active_bin_has_no_spread() {
        let a = synthetic_array(0, &[(9, 0, 500), (10, 100, 100), (11, 400, 0)]);
        let b = dlmm_book(10, 100, &[&a]).unwrap();
        assert_eq!((b.bid_bin, b.ask_bin), (10, 10));
        assert!(b.half_spread.abs() < 1e-12);
        assert!((b.mid_raw - 1.01f64.powi(10)).abs() < 1e-9);
    }

    #[test]
    fn dlmm_book_one_sided_active_bin_charges_half_a_bin() {
        // active bin 10 holds only Y (and X dust): the real ask is bin 11
        let a = synthetic_array(0, &[(9, 0, 500_000), (10, 1, 1_000_000), (11, 400_000, 0)]);
        let b = dlmm_book(10, 100, &[&a]).unwrap();
        assert_eq!((b.bid_bin, b.ask_bin), (10, 11));
        assert!((b.half_spread - (1.01f64.sqrt() - 1.0)).abs() < 1e-12);
    }

    #[test]
    fn dlmm_book_from_mainnet_jup_usdc() {
        let (_, pool) = fixture("meteora_dlmm_jup_usdc");
        let (_, arr) = fixture("meteora_dlmm_jup_usdc_bin_array_m2");
        let d = decode(PoolKind::MeteoraDlmm, &pool).unwrap();
        let (active, step) = d.active_bin.unwrap();
        assert_eq!((active, step), (-77, 200));
        let b = dlmm_book(active, step, &[&arr]).unwrap();
        // active bin holds ~$274 USDC and 0.0002 JUP: bid there, ask one 2% bin higher
        assert_eq!((b.bid_bin, b.ask_bin), (-77, -76));
        assert!(
            (b.half_spread * 1e4 - 99.5).abs() < 0.5,
            "{}",
            b.half_spread
        );
        // JUP and USDC both have 6 decimals: raw == UI. ~$137 per 1% (bid side is thinner)
        let usd_per_pct = b.depth_y_per_frac / 1e6 / 100.0;
        assert!((130.0..145.0).contains(&usd_per_pct), "{usd_per_pct}");
        // the phantom edge: active-bin price sits ~1% below the real mid
        assert!((b.mid_raw / d.price_b_per_a_raw - 1.0 - 0.00995).abs() < 1e-4);
    }

    #[test]
    fn scaled_ui_multiplier_follows_the_schedule() {
        let (_, nvdax) = fixture("mint_nvdax");
        // NVDAx: multiplier 1.0017011..., switching to 1.0028200... at 1796175000
        let before = decode_scaled_ui_multiplier(&nvdax, 1_796_174_999).unwrap();
        let after = decode_scaled_ui_multiplier(&nvdax, 1_796_175_000).unwrap();
        assert!((before - 1.001701196801074).abs() < 1e-12, "{before}");
        assert!((after - 1.0028200945446666).abs() < 1e-12, "{after}");
        assert_eq!(decode_mint_decimals(&nvdax).unwrap(), 8);
        // plain SPL mint: no extension
        let (_, usdc) = fixture("mint_usdc");
        assert_eq!(decode_scaled_ui_multiplier(&usdc, 1_796_175_000), None);
    }

    #[test]
    fn byreal_fork_decodes_as_raydium_clmm() {
        let (_, data) = fixture("byreal_clmm_nvdax_usdc");
        assert_eq!(
            PoolKind::from_owner(BYREAL_CLMM),
            Some(PoolKind::RaydiumClmm)
        );
        assert_eq!(
            PoolKind::from_owner(PANCAKESWAP_V3),
            Some(PoolKind::RaydiumClmm)
        );
        let d = decode(PoolKind::RaydiumClmm, &data).unwrap();
        assert_eq!(d.mint_b, USDC);
        let px = d.price_b_per_a(8, 6); // NVDAx 8 decimals, USDC 6
        assert!((140.0..160.0).contains(&px), "{px}");
        assert!(d.liquidity.unwrap() > 0 && d.fee_config.is_some());
    }

    #[test]
    fn transfer_fee_and_flags_from_token2022_mint() {
        // Anthropic PreStocks: 500 bps until epoch 1050, 100 bps after; permanent delegate;
        // transfer-hook extension present but with no program set
        let (_, m) = fixture("mint_anthrp_prestocks");
        let before = decode_token_traits(&m, 1049);
        let after = decode_token_traits(&m, 1050);
        assert!((before.transfer_fee - 0.05).abs() < 1e-12, "{before:?}");
        assert!((after.transfer_fee - 0.01).abs() < 1e-12, "{after:?}");
        assert!(after.permanent_delegate && !after.transfer_hook);
        // xStocks: no transfer fee, permanent delegate
        let (_, nvdax) = fixture("mint_nvdax");
        let t = decode_token_traits(&nvdax, 1050);
        assert_eq!(t.transfer_fee, 0.0);
        assert!(t.permanent_delegate);
        // plain SPL token: nothing
        let (_, usdc) = fixture("mint_usdc");
        assert_eq!(decode_token_traits(&usdc, 1050), TokenTraits::default());
    }

    #[test]
    fn raydium_amm_v4_prices_from_vault_reserves() {
        let (owner, data) = fixture("raydium_amm_v4_ray_usdc");
        assert_eq!(PoolKind::from_owner(&owner), Some(PoolKind::RaydiumAmmV4));
        let mut d = decode(PoolKind::RaydiumAmmV4, &data).unwrap();
        assert_eq!(d.mint_b, USDC);
        assert!((d.fee_rate.unwrap() - 0.0025).abs() < 1e-12);
        assert!(d.price_b_per_a_raw.is_nan()); // unknown until the vaults are read
        let v = d.vaults.clone().unwrap();
        // reserves net of pending PnL: 1,000 RAY and 1,300 USDC (+ PnL) -> $1.30
        d.set_reserves(1_000_000_000 + v.pnl_coin, 1_300_000_000 + v.pnl_pc);
        assert!((d.price_b_per_a(6, 6) - 1.3).abs() < 1e-12);
        // constant product: $1,300 of USDC reserve absorbs $6.50 per 1% move
        assert!((d.depth_raw_per_frac(true).unwrap() / 1e6 * 0.01 - 6.5).abs() < 1e-9);
        // a non-SwapOnly status is refused rather than mispriced
        let mut other = data.clone();
        other[0] = 1;
        assert!(decode(PoolKind::RaydiumAmmV4, &other).is_err());
    }
}
