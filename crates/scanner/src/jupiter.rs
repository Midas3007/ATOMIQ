//! Jupiter quote client + round-trip verifier: the ground truth for whether a
//! scanner signal survives real routing, price impact and fees.
//!
//! A signal is "verified" when USDC -> token (best route) -> USDC (best route) at
//! some size returns more USDC than it started with, after flash-loan fee and
//! transaction costs. Jupiter routes leg 1 through the cheap venue and leg 2
//! through the rich one on its own, so we don't need to pin pools.

use crate::config::ExecutionConfig;
use crate::dex::USDC;
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

pub struct Jupiter {
    http: reqwest::Client,
    base: String,
    key: Option<String>,
    gap: Duration,
    last: Mutex<Option<Instant>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Quote {
    pub in_amount: u64,
    pub out_amount: u64,
    pub price_impact_pct: f64,
    pub route: Vec<String>,
    /// pool address of each hop
    pub amm_keys: Vec<String>,
    /// full Jupiter response, needed later to request swap instructions
    #[serde(skip)]
    pub raw: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoundTrip {
    pub size_usd: f64,
    pub token_amount_raw: u64,
    pub back_usd: f64,
    pub flash_fee_usd: f64,
    pub tx_cost_usd: f64,
    pub profit_usd: f64,
    pub leg1_route: Vec<String>,
    pub leg2_route: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Verification {
    pub token_mint: String,
    pub best: Option<RoundTrip>,
    pub ladder: Vec<RoundTrip>,
    pub profitable: bool,
    pub error: Option<String>,
}

impl Jupiter {
    pub fn new(cfg: &ExecutionConfig) -> Result<Self> {
        let key = std::env::var(&cfg.jupiter_key_env)
            .ok()
            .filter(|k| !k.is_empty());
        let mut base = cfg.jupiter_base.trim_end_matches('/').to_string();
        if key.is_none() && base.starts_with("https://api.jup.ag") {
            // api.jup.ag needs a key; lite-api.jup.ag is Jupiter's keyless (rate-limited) host
            base = base.replacen("https://api.jup.ag", "https://lite-api.jup.ag", 1);
            tracing::warn!(%base, "${} not set: using Jupiter's keyless host", cfg.jupiter_key_env);
        }
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .user_agent("longtail-scanner/0.1")
                .build()?,
            base,
            key,
            gap: Duration::from_millis(cfg.jupiter_min_gap_ms),
            last: Mutex::new(None),
        })
    }

    async fn throttle(&self) {
        let mut last = self.last.lock().await;
        if let Some(t) = *last {
            if t.elapsed() < self.gap {
                tokio::time::sleep(self.gap - t.elapsed()).await;
            }
        }
        *last = Some(Instant::now());
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.throttle().await;
        let mut req = self.http.post(format!("{}{path}", self.base)).json(body);
        if let Some(k) = &self.key {
            req = req.header("x-api-key", k);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("Jupiter POST {path}"))?;
        let status = resp.status();
        let v: Value = resp.json().await.context("Jupiter JSON")?;
        if !status.is_success() {
            bail!("Jupiter {status} on {path}: {v}");
        }
        Ok(v)
    }

    pub async fn quote(
        &self,
        input: &str,
        output: &str,
        amount: u64,
        slippage_bps: u32,
        max_accounts: u32,
    ) -> Result<Quote> {
        self.quote_with(input, output, amount, slippage_bps, max_accounts, "")
            .await
    }

    /// Quote restricted to one Jupiter venue label (e.g. "Meteora"), direct routes only.
    /// Jupiter filters by venue, not pool: check `amm_keys` before trusting the price.
    pub async fn quote_venue(
        &self,
        input: &str,
        output: &str,
        amount: u64,
        label: &str,
    ) -> Result<Quote> {
        let enc: String = label
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        self.quote_with(input, output, amount, 50, 64, &format!("&dexes={enc}&onlyDirectRoutes=true"))
            .await
    }

    /// Program id -> venue label, as Jupiter names its venues.
    pub async fn program_labels(&self) -> Result<std::collections::HashMap<String, String>> {
        self.throttle().await;
        let mut req = self.http.get(format!("{}/program-id-to-label", self.base));
        if let Some(k) = &self.key {
            req = req.header("x-api-key", k);
        }
        let resp = req.send().await.context("Jupiter program labels")?;
        let status = resp.status();
        if !status.is_success() {
            bail!("Jupiter {status} on program-id-to-label");
        }
        resp.json().await.context("Jupiter labels JSON")
    }

    async fn quote_with(
        &self,
        input: &str,
        output: &str,
        amount: u64,
        slippage_bps: u32,
        max_accounts: u32,
        extra: &str,
    ) -> Result<Quote> {
        let mut attempt = 0;
        loop {
            self.throttle().await;
            let url = format!(
                "{}/quote?inputMint={input}&outputMint={output}&amount={amount}\
                 &slippageBps={slippage_bps}&restrictIntermediateTokens=true&maxAccounts={max_accounts}{extra}",
                self.base
            );
            let mut req = self.http.get(&url);
            if let Some(k) = &self.key {
                req = req.header("x-api-key", k);
            }
            let resp = req.send().await.context("Jupiter quote")?;
            let status = resp.status();
            if status.as_u16() == 429 && attempt < 4 {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(1_000 * 2u64.pow(attempt))).await;
                continue;
            }
            let v: Value = resp.json().await.context("Jupiter JSON")?;
            if !status.is_success() {
                bail!("Jupiter {status}: {v}");
            }
            let parse = |k: &str| -> Result<u64> {
                v[k].as_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| anyhow!("Jupiter quote missing {k}: {v}"))
            };
            return Ok(Quote {
                in_amount: parse("inAmount")?,
                out_amount: parse("outAmount")?,
                price_impact_pct: v["priceImpactPct"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0.0),
                route: v["routePlan"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| s["swapInfo"]["label"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                amm_keys: v["routePlan"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| s["swapInfo"]["ammKey"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                raw: v,
            });
        }
    }

    /// USDC -> token -> USDC at one notional size.
    pub async fn round_trip(
        &self,
        cfg: &ExecutionConfig,
        token: &str,
        size_usd: f64,
    ) -> Result<RoundTrip> {
        let amount_in = (size_usd * 1e6).round() as u64; // USDC has 6 decimals
        let q1 = self
            .quote(
                USDC,
                token,
                amount_in,
                cfg.slippage_bps,
                cfg.max_accounts_per_leg,
            )
            .await?;
        let q2 = self
            .quote(
                token,
                USDC,
                q1.out_amount,
                cfg.slippage_bps,
                cfg.max_accounts_per_leg,
            )
            .await?;
        let back_usd = q2.out_amount as f64 / 1e6;
        let flash_fee_usd = size_usd * cfg.flash_fee_bps / 1e4;
        Ok(RoundTrip {
            size_usd,
            token_amount_raw: q1.out_amount,
            back_usd,
            flash_fee_usd,
            tx_cost_usd: cfg.tx_cost_usd,
            profit_usd: back_usd - size_usd - flash_fee_usd - cfg.tx_cost_usd,
            leg1_route: q1.route,
            leg2_route: q2.route,
        })
    }

    /// Try a ladder of sizes around the scanner's estimate; report the best.
    pub async fn verify(
        &self,
        cfg: &ExecutionConfig,
        token: &str,
        est_size_usd: Option<f64>,
    ) -> Verification {
        let mut sizes: Vec<f64> = cfg.ladder_usd.clone();
        if let Some(s) = est_size_usd {
            if s >= 10.0 {
                sizes.push((s / 10.0).round() * 10.0);
            }
        }
        sizes.retain(|s| *s <= cfg.max_trade_usd);
        sizes.sort_by(f64::total_cmp);
        sizes.dedup();

        let mut ladder = Vec::new();
        let mut error = None;
        for s in sizes {
            match self.round_trip(cfg, token, s).await {
                Ok(rt) => {
                    // past the peak: bigger sizes only lose more
                    let falling = ladder.last().is_some_and(|prev: &RoundTrip| {
                        rt.profit_usd < prev.profit_usd && rt.profit_usd < 0.0
                    });
                    ladder.push(rt);
                    if falling {
                        break;
                    }
                }
                Err(e) => {
                    error = Some(e.to_string());
                    break;
                }
            }
        }
        let best = ladder
            .iter()
            .max_by(|a, b| a.profit_usd.total_cmp(&b.profit_usd))
            .cloned();
        Verification {
            token_mint: token.to_string(),
            profitable: best.as_ref().is_some_and(|b| b.profit_usd > 0.0),
            best,
            ladder,
            error,
        }
    }
}
