//! Thin client over CoinGecko's on-chain (GeckoTerminal) endpoints.
//!
//! All three tiers share the same JSON:API schema, only the base URL and auth header differ:
//!   pro    -> https://pro-api.coingecko.com/api/v3/onchain   (x-cg-pro-api-key)
//!   demo   -> https://api.coingecko.com/api/v3/onchain       (x-cg-demo-api-key)
//!   public -> https://api.geckoterminal.com/api/v2           (no key, tight rate limit)

use crate::config::{CgTier, CoinGeckoConfig};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

pub const NETWORK: &str = "solana";

#[derive(Debug, Clone, Serialize)]
pub struct PoolInfo {
    pub address: String,
    pub name: String,
    pub dex_id: String,
    pub base_mint: String,
    pub quote_mint: String,
    pub base_symbol: String,
    pub quote_symbol: String,
    pub base_price_usd: Option<f64>,
    pub quote_price_usd: Option<f64>,
    pub reserve_usd: f64,
    pub volume_24h_usd: f64,
    pub created_at: Option<DateTime<Utc>>,
    /// Swaps in the last hour (buys + sells), from CoinGecko's pool `transactions.h1`.
    pub tx_h1: Option<u64>,
}

/// Recent trading on one pool, from CoinGecko's on-chain trades endpoint (last 24 h).
/// A pool that hasn't traded for a while has a stale price: the usual source of a
/// mid-price "edge" that isn't really there.
#[derive(Debug, Clone, Serialize)]
pub struct PoolActivity {
    pub pool: String,
    pub last_trade_at: Option<DateTime<Utc>>,
    pub trades_1h: usize,
    pub trades_24h: usize,
    pub last_trade_usd: Option<f64>,
    /// The endpoint returns at most 300 trades: on a busy pool the counts are a floor.
    pub capped: bool,
}

impl PoolInfo {
    /// Price of `mint` in USD according to CoinGecko, if `mint` is one side of this pool.
    pub fn price_usd_of(&self, mint: &str) -> Option<f64> {
        if mint == self.base_mint {
            self.base_price_usd
        } else if mint == self.quote_mint {
            self.quote_price_usd
        } else {
            None
        }
    }
    pub fn other_side(&self, mint: &str) -> Option<&str> {
        if mint == self.base_mint {
            Some(&self.quote_mint)
        } else if mint == self.quote_mint {
            Some(&self.base_mint)
        } else {
            None
        }
    }
    pub fn symbol_of(&self, mint: &str) -> &str {
        if mint == self.base_mint {
            &self.base_symbol
        } else {
            &self.quote_symbol
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CategoryCoin {
    pub id: String,
    pub symbol: String,
    pub mint: String,
    pub volume_24h_usd: f64,
    pub price_usd: Option<f64>,
}

pub struct CoinGecko {
    http: reqwest::Client,
    /// on-chain (GeckoTerminal-schema) endpoints
    base: String,
    /// core v3 API (categories, markets, coin list); not available on the keyless tier
    core: Option<String>,
    /// coin id -> Solana mint, fetched once
    solana_mints: Mutex<Option<std::collections::HashMap<String, String>>>,
    auth: Option<(&'static str, String)>,
    gap: Duration,
    last: Mutex<Option<Instant>>,
}

impl CoinGecko {
    pub fn new(cfg: &CoinGeckoConfig) -> Result<Self> {
        let key = std::env::var(&cfg.api_key_env)
            .ok()
            .filter(|k| !k.is_empty());
        let tier = match (cfg.tier, &key) {
            (CgTier::Pro | CgTier::Demo, None) => {
                tracing::warn!(
                    "${} not set: falling back to the keyless GeckoTerminal tier \
                     (slower, no categories). Get a free key at https://www.coingecko.com/en/api",
                    cfg.api_key_env
                );
                CgTier::Public
            }
            (t, _) => t,
        };
        let (base, core, auth) = match tier {
            CgTier::Pro => (
                "https://pro-api.coingecko.com/api/v3/onchain",
                Some("https://pro-api.coingecko.com/api/v3"),
                Some((
                    "x-cg-pro-api-key",
                    key.ok_or_else(|| anyhow!("tier=pro needs ${}", cfg.api_key_env))?,
                )),
            ),
            CgTier::Demo => (
                "https://api.coingecko.com/api/v3/onchain",
                Some("https://api.coingecko.com/api/v3"),
                Some((
                    "x-cg-demo-api-key",
                    key.ok_or_else(|| anyhow!("tier=demo needs ${}", cfg.api_key_env))?,
                )),
            ),
            CgTier::Public => ("https://api.geckoterminal.com/api/v2", None, None),
        };
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .user_agent("longtail-scanner/0.1")
                .build()?,
            base: base.to_string(),
            core: core.map(str::to_string),
            solana_mints: Mutex::new(None),
            auth,
            // keyless GeckoTerminal is ~10 req/min in practice; pacing beats 429 backoff
            gap: Duration::from_millis(if tier == CgTier::Public {
                cfg.min_request_gap_ms.max(6_200)
            } else {
                cfg.min_request_gap_ms
            }),
            last: Mutex::new(None),
        })
    }

    async fn get(&self, path_and_query: &str) -> Result<Value> {
        self.get_url(&format!("{}{}", self.base, path_and_query))
            .await
    }

    async fn get_core(&self, path_and_query: &str) -> Result<Value> {
        let core = self.core.as_ref().ok_or_else(|| {
            anyhow!("CoinGecko categories need tier = \"pro\" or \"demo\" (an API key)")
        })?;
        self.get_url(&format!("{core}{path_and_query}")).await
    }

    async fn get_url(&self, url: &str) -> Result<Value> {
        let mut attempt = 0u32;
        loop {
            {
                // simple client-side rate limiter
                let mut last = self.last.lock().await;
                if let Some(t) = *last {
                    let elapsed = t.elapsed();
                    if elapsed < self.gap {
                        tokio::time::sleep(self.gap - elapsed).await;
                    }
                }
                *last = Some(Instant::now());
            }
            let mut req = self.http.get(url).header("accept", "application/json");
            if let Some((h, k)) = &self.auth {
                req = req.header(*h, k);
            }
            let resp = req.send().await.with_context(|| format!("GET {url}"))?;
            let status = resp.status();
            if status.as_u16() == 429 && attempt < 5 {
                attempt += 1;
                let wait = Duration::from_secs(2u64.pow(attempt).min(60));
                tracing::warn!(?wait, "CoinGecko rate limited, backing off");
                tokio::time::sleep(wait).await;
                continue;
            }
            let body: Value = resp.json().await.context("decoding CoinGecko JSON")?;
            if !status.is_success() {
                bail!("CoinGecko {status} for {url}: {body}");
            }
            return Ok(body);
        }
    }

    /// Map of CoinGecko coin id -> Solana mint (one large call, cached).
    pub async fn solana_mints(&self) -> Result<std::collections::HashMap<String, String>> {
        if let Some(m) = self.solana_mints.lock().await.as_ref() {
            return Ok(m.clone());
        }
        let v = self.get_core("/coins/list?include_platform=true").await?;
        let map: std::collections::HashMap<String, String> = v
            .as_array()
            .ok_or_else(|| anyhow!("unexpected /coins/list payload"))?
            .iter()
            .filter_map(|c| {
                let mint = c["platforms"]["solana"]
                    .as_str()
                    .filter(|m| !m.is_empty())?;
                Some((c["id"].as_str()?.to_string(), mint.to_string()))
            })
            .collect();
        *self.solana_mints.lock().await = Some(map.clone());
        Ok(map)
    }

    /// Coins in a CoinGecko category that live on Solana, by 24h volume (desc).
    pub async fn category_solana_coins(&self, category: &str) -> Result<Vec<CategoryCoin>> {
        let mints = self.solana_mints().await?;
        let mut out = Vec::new();
        for page in 1..=4 {
            let v = self
                .get_core(&format!(
                    "/coins/markets?vs_currency=usd&category={}&order=volume_desc&per_page=250&page={page}",
                    urlencode(category)
                ))
                .await?;
            let arr = v
                .as_array()
                .ok_or_else(|| anyhow!("unexpected /coins/markets payload: {v}"))?;
            for c in arr {
                let Some(id) = c["id"].as_str() else { continue };
                if let Some(mint) = mints.get(id) {
                    out.push(CategoryCoin {
                        id: id.to_string(),
                        symbol: c["symbol"].as_str().unwrap_or_default().to_string(),
                        mint: mint.clone(),
                        volume_24h_usd: c["total_volume"].as_f64().unwrap_or(0.0),
                        price_usd: c["current_price"].as_f64(),
                    });
                }
            }
            if arr.len() < 250 {
                break;
            }
        }
        out.sort_by(|a, b| b.volume_24h_usd.total_cmp(&a.volume_24h_usd));
        Ok(out)
    }

    /// Recent trades on one pool (CoinGecko returns up to 300 from the last 24 h).
    pub async fn pool_activity(&self, pool: &str) -> Result<PoolActivity> {
        let v = self
            .get(&format!("/networks/{NETWORK}/pools/{pool}/trades"))
            .await?;
        let trades = v["data"].as_array().cloned().unwrap_or_default();
        let ts: Vec<DateTime<Utc>> = trades
            .iter()
            .filter_map(|t| t["attributes"]["block_timestamp"].as_str())
            .filter_map(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
            .collect();
        let hour_ago = Utc::now() - chrono::Duration::hours(1);
        Ok(PoolActivity {
            pool: pool.to_string(),
            last_trade_at: ts.iter().max().copied(),
            trades_1h: ts.iter().filter(|t| **t >= hour_ago).count(),
            trades_24h: ts.len(),
            last_trade_usd: trades
                .first()
                .and_then(|t| num(&t["attributes"]["volume_in_usd"])),
            capped: trades.len() >= 300,
        })
    }

    /// Free-text pool search (symbol, name or address).
    pub async fn search_pools(&self, query: &str) -> Result<Vec<PoolInfo>> {
        let q = urlencode(query);
        let v = self
            .get(&format!("/search/pools?query={q}&network={NETWORK}&page=1"))
            .await?;
        parse_pools(&v)
    }

    /// Top pools for a token, sorted by liquidity.
    pub async fn token_pools(&self, mint: &str) -> Result<Vec<PoolInfo>> {
        let v = self
            .get(&format!("/networks/{NETWORK}/tokens/{mint}/pools?page=1"))
            .await?;
        parse_pools(&v)
    }

    pub async fn trending_pools(&self) -> Result<Vec<PoolInfo>> {
        let v = self
            .get(&format!("/networks/{NETWORK}/trending_pools?page=1"))
            .await?;
        parse_pools(&v)
    }

    /// Fetch specific pools by address (max 30 per call on CoinGecko).
    /// Used by the upcoming dashboard to refresh tracked pools cheaply.
    #[allow(dead_code)]
    pub async fn pools_multi(&self, addresses: &[String]) -> Result<Vec<PoolInfo>> {
        let mut out = Vec::new();
        for chunk in addresses.chunks(30) {
            let v = self
                .get(&format!(
                    "/networks/{NETWORK}/pools/multi/{}",
                    chunk.join(",")
                ))
                .await?;
            out.extend(parse_pools(&v)?);
        }
        Ok(out)
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

fn strip_network(id: &str) -> String {
    id.strip_prefix("solana_").unwrap_or(id).to_string()
}

/// "NVDAx / USDC 0.25%" -> ("NVDAx", "USDC")
fn split_name(name: &str) -> (String, String) {
    let mut parts = name.splitn(2, " / ");
    let base = parts.next().unwrap_or("").trim().to_string();
    let quote = parts
        .next()
        .unwrap_or("")
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    (base, quote)
}

pub fn parse_pools(v: &Value) -> Result<Vec<PoolInfo>> {
    let data = v
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| anyhow!("unexpected CoinGecko payload: {v}"))?;
    let mut out = Vec::with_capacity(data.len());
    for p in data {
        let a = &p["attributes"];
        let r = &p["relationships"];
        let name = a["name"].as_str().unwrap_or_default().to_string();
        let (base_symbol, quote_symbol) = split_name(&name);
        let address = a["address"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| strip_network(p["id"].as_str().unwrap_or_default()));
        let (Some(base), Some(quote)) = (
            r["base_token"]["data"]["id"].as_str(),
            r["quote_token"]["data"]["id"].as_str(),
        ) else {
            continue;
        };
        out.push(PoolInfo {
            address,
            name,
            dex_id: r["dex"]["data"]["id"]
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
            base_mint: strip_network(base),
            quote_mint: strip_network(quote),
            base_symbol,
            quote_symbol,
            base_price_usd: num(&a["base_token_price_usd"]),
            quote_price_usd: num(&a["quote_token_price_usd"]),
            reserve_usd: num(&a["reserve_in_usd"]).unwrap_or(0.0),
            volume_24h_usd: num(&a["volume_usd"]["h24"]).unwrap_or(0.0),
            created_at: a["pool_created_at"]
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc)),
            tx_h1: {
                let h1 = &a["transactions"]["h1"];
                match (h1["buys"].as_u64(), h1["sells"].as_u64()) {
                    (None, None) => None,
                    (b, s) => Some(b.unwrap_or(0) + s.unwrap_or(0)),
                }
            },
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names() {
        assert_eq!(split_name("NVDAx / USDC"), ("NVDAx".into(), "USDC".into()));
        assert_eq!(
            split_name("SOL / USDC 0.04%"),
            ("SOL".into(), "USDC".into())
        );
    }

    #[test]
    fn parses_pool_payload() {
        let v: Value = serde_json::from_str(
            r#"{"data":[{"id":"solana_49iM","type":"pool","attributes":{
                "address":"49iM","name":"NVDAx / USDC","base_token_price_usd":"152.70",
                "quote_token_price_usd":"1.0001","reserve_in_usd":"2582955.44",
                "volume_usd":{"h24":"3719522.16"},"pool_created_at":"2025-06-30T12:00:00Z"},
                "relationships":{"base_token":{"data":{"id":"solana_Xsc9","type":"token"}},
                "quote_token":{"data":{"id":"solana_EPjF","type":"token"}},
                "dex":{"data":{"id":"raydium-clmm","type":"dex"}}}}]}"#,
        )
        .unwrap();
        let p = &parse_pools(&v).unwrap()[0];
        assert_eq!(p.base_mint, "Xsc9");
        assert_eq!(p.dex_id, "raydium-clmm");
        assert!((p.base_price_usd.unwrap() - 152.70).abs() < 1e-9);
        assert!(p.created_at.is_some());
    }
}
