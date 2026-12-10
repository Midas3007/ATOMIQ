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
    #[serde(default)]
    pub execution: ExecutionConfig,
    #[serde(default)]
    pub venue_quotes: VenueQuotesConfig,
    #[serde(default)]
    pub live: LiveConfig,
}

/// Live sending (back-running) as Jito bundles. Off unless `enabled = true` here AND
/// `watch --live` AND a keypair file named by `keypair_env`: all three, on purpose.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LiveConfig {
    pub enabled: bool,
    /// Environment variable holding the path to the bot wallet's keypair file
    /// (solana-keygen JSON). The key never goes in the repo or the config.
    pub keypair_env: String,
    pub jito_url: String,
    /// Largest flash-loan size the bot may send, USD.
    pub max_trade_usd: f64,
    /// The on-chain guard makes the transaction fail unless it nets at least this much,
    /// after the Jito tip and fees.
    pub min_profit_usd: f64,
    /// Share of the quoted profit paid as the Jito tip (higher lands more often).
    pub tip_share: f64,
    pub max_tip_lamports: u64,
    /// Simulate on mainnet before sending (adds ~0.3 s; a failing bundle costs nothing anyway).
    pub simulate_before_send: bool,
    pub max_sends_per_hour: u32,
    /// A pool whose price moves this much in one update counts as a jump (a big swap
    /// just went through): its token jumps the verification queue.
    pub jump_bps: f64,
    pub live_jsonl: String,
    /// Keep the wallet's SOL topped up from its USDC profits (tips and fees are paid in SOL,
    /// profits land in USDC). Only spends USDC already in the wallet, never borrowed funds.
    pub auto_topup: bool,
    /// Top up when SOL falls below this...
    pub topup_below_sol: f64,
    /// ...back to this.
    pub topup_to_sol: f64,
    /// Most USDC one top-up may spend.
    pub topup_max_usd: f64,
    /// At most one top-up per this many seconds.
    pub topup_min_interval_secs: u64,
}
impl Default for LiveConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            keypair_env: "ATOMIQ_KEYPAIR".into(),
            jito_url: "https://mainnet.block-engine.jito.wtf/api/v1".into(),
            max_trade_usd: 500.0,
            min_profit_usd: 0.10,
            tip_share: 0.5,
            max_tip_lamports: 5_000_000,
            simulate_before_send: true,
            max_sends_per_hour: 60,
            jump_bps: 30.0,
            live_jsonl: "live.jsonl".into(),
            auto_topup: true,
            topup_below_sol: 0.01,
            topup_to_sol: 0.03,
            topup_max_usd: 10.0,
            topup_min_interval_secs: 3600,
        }
    }
}

/// Pricing venues we don't decode from a buy and a sell Jupiter quote through the pool.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct VenueQuotesConfig {
    pub enabled: bool,
    /// Seconds between rounds (each round costs two Jupiter quotes per pool).
    pub interval_secs: u64,
    /// Notional of each probe quote, USD.
    pub probe_usd: f64,
}
impl Default for VenueQuotesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_secs: 60,
            probe_usd: 500.0,
        }
    }
}

/// Quote/verify (and later execute) settings.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ExecutionConfig {
    pub jupiter_base: String,
    pub jupiter_key_env: String,
    pub jupiter_min_gap_ms: u64,
    pub slippage_bps: u32,
    /// Leg 2 sells leg 1's quoted output minus this (absorbs per-slot repricing).
    pub leg2_haircut_bps: f64,
    /// Both legs + flash loan + tip must fit one transaction: keep routes small.
    pub max_accounts_per_leg: u32,
    /// Kamino flash-loan fee (bps). Set per reserve on-chain; verify before going live.
    pub flash_fee_bps: f64,
    /// Base fee + priority fee + Jito tip, in USD.
    pub tx_cost_usd: f64,
    pub ladder_usd: Vec<f64>,
    pub max_trade_usd: f64,
    pub verified_jsonl: String,
    /// Don't re-verify the same token more often than this.
    pub verify_cooldown_secs: u64,
    /// After Jupiter rejects a token, hold back its signals this long unless the edge grows
    /// materially (> max(10 bps, 25%) above the rejected one): stops re-alerting on a
    /// mispricing that real quotes already showed isn't executable.
    pub reject_cooldown_secs: u64,
    /// After Jupiter rejects the same buy->sell pool pair twice in a row, mute that pair this
    /// long even if its edge keeps growing: a gap that widens while every real quote says no is
    /// a frozen pool drifting away from the market, not a bigger opportunity.
    pub repeat_reject_mute_secs: u64,
    /// Kamino main-market USDC reserve (flash-loan source).
    pub kamino_usdc_reserve: String,
    /// Bot wallet public key. If it holds < 0.01 SOL, simulations run as a funded
    /// mainnet account instead (nothing is signed or sent).
    pub wallet: Option<String>,
    /// Optional funded account to impersonate in simulations (auto-discovered if empty).
    pub sim_payer: Option<String>,
    pub compute_unit_limit: u32,
    pub compute_unit_price_micro_lamports: u64,
    pub tip_lamports: u64,
    /// Automatically simulate signals that Jupiter verifies as profitable (watch mode).
    pub simulate_verified: bool,
    pub simulated_jsonl: String,
}

impl Default for ExecutionConfig {
    fn default() -> Self {
        Self {
            jupiter_base: "https://api.jup.ag/swap/v1".into(),
            jupiter_key_env: "JUPITER_API_KEY".into(),
            jupiter_min_gap_ms: 1_100,
            slippage_bps: 30,
            leg2_haircut_bps: 2.0,
            max_accounts_per_leg: 24,
            flash_fee_bps: 0.1,
            tx_cost_usd: 0.05,
            ladder_usd: vec![100.0, 500.0, 2_000.0, 10_000.0],
            max_trade_usd: 25_000.0,
            verified_jsonl: "verified.jsonl".into(),
            verify_cooldown_secs: 60,
            reject_cooldown_secs: 900,
            repeat_reject_mute_secs: 21_600,
            kamino_usdc_reserve: "D6q6wuQSrifJKZYpR1M8R4YawnLDtDsMmWM1NbBmgJ59".into(),
            wallet: None,
            sim_payer: None,
            compute_unit_limit: 1_400_000,
            compute_unit_price_micro_lamports: 10_000,
            tip_lamports: 10_000,
            simulate_verified: true,
            simulated_jsonl: "simulated.jsonl".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CgTier {
    /// Paid / hackathon Analyst key: pro-api.coingecko.com
    Pro,
    /// Free demo key: api.coingecko.com
    Demo,
    /// No key: api.geckoterminal.com (same on-chain schema, ~10 req/min in practice)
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
    /// Estimated profit (USD) needed to bother: covers priority fee + Jito tip.
    #[serde(default = "default_min_profit")]
    pub min_profit_usd: f64,
    /// Cap on estimated trade size (USD).
    #[serde(default = "default_max_trade")]
    pub max_trade_usd: f64,
}

fn default_min_profit() -> f64 {
    0.50
}
fn default_max_trade() -> f64 {
    25_000.0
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
    /// CoinGecko category ids (e.g. "xstocks-ecosystem", "ondo-tokenized-assets").
    /// Every Solana coin in them is a candidate, ranked by 24h volume. Needs an API key.
    #[serde(default)]
    pub categories: Vec<String>,
    /// Resolved by symbol search only when `categories` can't be loaded (keyless tier),
    /// so the scanner still covers the main tokenized stocks without an API key.
    #[serde(default)]
    pub fallback_symbols: Vec<String>,
    /// Categories loaded for their CoinGecko prices only (cross-issuer reference), without
    /// pool discovery: e.g. Ondo, whose volume is mostly on other chains.
    #[serde(default)]
    pub reference_categories: Vec<String>,
    /// How many coins to take from `categories` (highest volume first).
    #[serde(default = "default_top_n")]
    pub top_n: usize,
    /// Skip category coins below this 24h volume.
    #[serde(default)]
    pub min_coin_volume_usd: f64,
}

fn default_top_n() -> usize {
    40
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
        let mut cfg: Config = toml::from_str(&raw).context("parsing config")?;
        // COINGECKO_TIER=pro|demo|public (e.g. from .env) overrides config.toml, so a
        // free Demo key works without editing the config.
        if let Ok(t) = std::env::var("COINGECKO_TIER") {
            if !t.trim().is_empty() {
                cfg.coingecko.tier = toml::Value::String(t.trim().to_lowercase())
                    .try_into()
                    .with_context(|| format!("COINGECKO_TIER={t}: expected pro, demo or public"))?;
            }
        }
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
