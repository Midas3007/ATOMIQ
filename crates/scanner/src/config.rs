use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub coingecko: CoinGeckoConfig,
    pub rpc: RpcConfig,
    #[serde(default)]
    pub filters: Filters,
    pub thresholds: Thresholds,
    #[serde(default)]
    pub universe: Vec<UniverseGroup>,
    #[serde(default)]
    pub trending: TrendingConfig,
    #[serde(default)]
    pub output: OutputConfig,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CgTier {
    /// Paid / hackathon Analyst key: pro-api.coingecko.com
    Pro,
    /// Free demo key: api.coingecko.com
    Demo,
    /// No key: api.geckoterminal.com (same on-chain schema, ~30 req/min)
    Public,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CoinGeckoConfig {
    pub tier: CgTier,
    #[serde(default = "default_key_env")]
    pub api_key_env: String,
    #[serde(default = "default_refresh")]
    pub refresh_secs: u64,
    /// Minimum delay between CoinGecko requests (ms). Analyst ≈ 500 req/min, public ≈ 30.
    #[serde(default = "default_cg_gap")]
    pub min_request_gap_ms: u64,
}

fn default_key_env() -> String {
    "COINGECKO_API_KEY".into()
}
fn default_refresh() -> u64 {
    180
}
fn default_cg_gap() -> u64 {
    250
}

#[derive(Debug, Clone, Deserialize)]
pub struct RpcConfig {
    pub http_url: String,
    pub ws_url: String,
    #[serde(default = "default_poll")]
    pub poll_ms: u64,
}
fn default_poll() -> u64 {
    1500
}

#[derive(Debug, Clone, Deserialize)]
pub struct Filters {
    pub min_reserve_usd: f64,
    pub min_volume_24h_usd: f64,
    pub max_pools_per_token: usize,
    /// Quote tokens a route may pass through besides USDC/USDT/SOL. Each must be
    /// liquid against USDC (and ideally flash-borrowable on Kamino).
    #[serde(default)]
    pub extra_quote_mints: Vec<String>,
}
impl Default for Filters {
    fn default() -> Self {
        Self {
            min_reserve_usd: 10_000.0,
            min_volume_24h_usd: 2_000.0,
            max_pools_per_token: 8,
            extra_quote_mints: Vec::new(),
        }
    }
}

/// Minimum *net* edge (after estimated pool fees) in basis points before we flag an opportunity.
#[derive(Debug, Clone, Deserialize)]
pub struct Thresholds {
    pub stock_min_net_bps: f64,
    /// Used when US equity markets are closed (on-chain pools keep trading on stale info).
    pub stock_closed_min_net_bps: f64,
    pub fx_min_net_bps: f64,
    pub alt_min_net_bps: f64,
    pub longtail_min_net_bps: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetClass {
    /// Tokenized equities (xStocks, Ondo Global Markets, ...)
    Stock,
    /// Fiat-backed stablecoins in non-USD (EURC, ...) plus USD stables vs each other
    Fx,
    /// Established alts (JUP, BONK, WIF, ...)
    Alt,
    /// Auto-discovered trending / new tokens — highest risk
    Longtail,
}

impl AssetClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            AssetClass::Stock => "stock",
            AssetClass::Fx => "fx",
            AssetClass::Alt => "alt",
            AssetClass::Longtail => "longtail",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct UniverseGroup {
    pub class: AssetClass,
    /// Symbols resolved via CoinGecko on-chain pool search. The canonical mint for a
    /// symbol is the one with the most liquidity, which filters out copycat tokens.
    #[serde(default)]
    pub symbols: Vec<String>,
    /// Explicit mints (skip symbol resolution). Prefer these once you've verified them.
    #[serde(default)]
    pub mints: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrendingConfig {
    pub enabled: bool,
    pub min_reserve_usd: f64,
    pub min_age_hours: f64,
    pub max_tokens: usize,
}
impl Default for TrendingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            min_reserve_usd: 50_000.0,
            min_age_hours: 24.0,
            max_tokens: 10,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct OutputConfig {
    pub opportunities_jsonl: String,
    /// Don't re-log the same (token, buy pool, sell pool) more often than this.
    pub dedupe_secs: u64,
}
impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            opportunities_jsonl: "opportunities.jsonl".into(),
            dedupe_secs: 30,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let cfg: Config = toml::from_str(&raw).context("parsing config")?;
        Ok(cfg)
    }

    pub fn min_net_bps(&self, class: AssetClass, us_market_open: bool) -> f64 {
        match class {
            AssetClass::Stock if us_market_open => self.thresholds.stock_min_net_bps,
            AssetClass::Stock => self.thresholds.stock_closed_min_net_bps,
            AssetClass::Fx => self.thresholds.fx_min_net_bps,
            AssetClass::Alt => self.thresholds.alt_min_net_bps,
            AssetClass::Longtail => self.thresholds.longtail_min_net_bps,
        }
    }
}
