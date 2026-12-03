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

pub const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
pub const WSOL: &str = "So11111111111111111111111111111111111111112";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum PoolKind {
    RaydiumClmm,
    OrcaWhirlpool,
    MeteoraDlmm,
}

impl PoolKind {
    pub fn from_owner(owner: &str) -> Option<Self> {
        match owner {
            RAYDIUM_CLMM => Some(Self::RaydiumClmm),
            ORCA_WHIRLPOOL => Some(Self::OrcaWhirlpool),
            METEORA_DLMM => Some(Self::MeteoraDlmm),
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
}

impl DecodedPool {
    /// Quote notional (raw units of the quote mint) needed to move the price by a
    /// fraction `1.0` under a linear approximation, within the current tick range:
    /// dy = L * d(sqrtP) ~ L * sqrtP * x/2  (quote = B),  dx = L * d(1/sqrtP) ~ L/sqrtP * x/2 (quote = A).
    pub fn depth_raw_per_frac(&self, quote_is_b: bool) -> Option<f64> {
        let l = self.liquidity? as f64;
        let s = self.sqrt_price_raw?;
        if l <= 0.0 || s <= 0.0 {
            return None;
        }
        Some(if quote_is_b { l * s / 2.0 } else { l / s / 2.0 })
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
            })
        }
        // LbPair: disc(8) StaticParameters(32: base_factor u16 @8 ... base_fee_power_factor u8 @38)
        //   VariableParameters(32) bump(1) bin_step_seed(2) pair_type(1) active_id i32 @76
        //   bin_step u16 @80 status(1) ... token_x_mint @88 token_y_mint @120
        PoolKind::MeteoraDlmm => {
            if d.len() < 152 {
                bail!("dlmm account too short: {}", d.len());
            }
            let bin_step = u16_at(d, 80);
            let active_id = i32_at(d, 76);
            let base_factor = u16_at(d, 8) as f64;
            let power = d[38] as i32;
            // Base fee only; the volatility-driven variable fee comes on top, so this is a lower bound.
            let base_fee = base_factor * bin_step as f64 * 10.0 * 10f64.powi(power) / 1e9;
            Ok(DecodedPool {
                kind,
                mint_a: pubkey_at(d, 88),
                mint_b: pubkey_at(d, 120),
                price_b_per_a_raw: (1.0 + bin_step as f64 / 10_000.0).powi(active_id),
                fee_rate: Some(base_fee),
                fee_config: None,
                liquidity: None,
                sqrt_price_raw: None,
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

/// SPL Token / Token-2022 mint: decimals live at byte 44 in both programs.
pub fn decode_mint_decimals(d: &[u8]) -> Result<u8> {
    if d.len() < 45 {
        bail!("mint account too short: {}", d.len());
    }
    Ok(d[44])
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
        assert_nvdax_usdc("meteora_dlmm_nvdax_usdc", PoolKind::MeteoraDlmm, Some(2.0));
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
}
