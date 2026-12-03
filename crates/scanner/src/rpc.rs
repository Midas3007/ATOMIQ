//! Minimal Solana JSON-RPC client: just what the scanner needs, without pulling in
//! the full solana-client dependency tree.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Account {
    pub owner: String,
    pub lamports: u64,
    pub data: Vec<u8>,
}

#[derive(Clone)]
pub struct Rpc {
    http: reqwest::Client,
    url: String,
}

pub fn decode_account(v: &Value) -> Result<Option<Account>> {
    if v.is_null() {
        return Ok(None);
    }
    let owner = v["owner"]
        .as_str()
        .ok_or_else(|| anyhow!("account without owner"))?
        .to_string();
    let b64 = v["data"][0]
        .as_str()
        .ok_or_else(|| anyhow!("account data not base64"))?;
    let data = base64::engine::general_purpose::STANDARD.decode(b64)?;
    let lamports = v["lamports"].as_u64().unwrap_or(0);
    Ok(Some(Account {
        owner,
        lamports,
        data,
    }))
}

impl Rpc {
    pub fn new(url: &str) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .build()?,
            url: url.to_string(),
        })
    }

    /// POST a JSON-RPC request, retrying rate limits (HTTP 429 / code 429) with backoff.
    /// Free public RPCs throttle per method, so short bursts are normal.
    async fn request(&self, method: &str, params: &Value) -> Result<Value> {
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let mut attempt = 0u32;
        loop {
            let resp = self
                .http
                .post(&self.url)
                .json(&body)
                .send()
                .await
                .with_context(|| format!("RPC {method}"))?;
            let http_429 = resp.status().as_u16() == 429;
            let v: Value = if http_429 {
                Value::Null
            } else {
                resp.json().await?
            };
            let rate_limited = http_429 || v["error"]["code"].as_i64() == Some(429);
            if rate_limited && attempt < 5 {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(500 * 2u64.pow(attempt))).await;
                continue;
            }
            if let Some(err) = v.get("error") {
                bail!("RPC {method} error: {err}");
            }
            if rate_limited {
                bail!("RPC {method}: rate limited");
            }
            return Ok(v);
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<(u64, Value)> {
        let v = self.request(method, &params).await?;
        let slot = v["result"]["context"]["slot"].as_u64().unwrap_or(0);
        Ok((slot, v["result"]["value"].clone()))
    }

    /// Raw JSON-RPC call returning `result`.
    pub async fn raw(&self, method: &str, params: Value) -> Result<Value> {
        Ok(self.request(method, &params).await?["result"].clone())
    }

    pub async fn get_account_full(&self, address: &str) -> Result<Option<Account>> {
        self.get_account(address).await
    }

    /// SPL token account balance (raw units); None if the account doesn't exist.
    pub async fn token_balance(&self, address: &str) -> Result<Option<u64>> {
        Ok(self
            .get_account(address)
            .await?
            .filter(|a| a.data.len() >= 72)
            .map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap())))
    }

    pub async fn get_account(&self, address: &str) -> Result<Option<Account>> {
        let (_, v) = self
            .call(
                "getAccountInfo",
                json!([address, {"encoding":"base64","commitment":"processed"}]),
            )
            .await?;
        decode_account(&v)
    }

    /// Returns (slot, accounts) in the same order as `addresses`. Batches by 100.
    pub async fn get_multiple(&self, addresses: &[String]) -> Result<(u64, Vec<Option<Account>>)> {
        let mut out = Vec::with_capacity(addresses.len());
        let mut slot = 0;
        for chunk in addresses.chunks(100) {
            let (s, v) = self
                .call(
                    "getMultipleAccounts",
                    json!([chunk, {"encoding":"base64","commitment":"processed"}]),
                )
                .await?;
            slot = slot.max(s);
            let arr = v
                .as_array()
                .ok_or_else(|| anyhow!("getMultipleAccounts: unexpected payload"))?;
            for a in arr {
                out.push(decode_account(a)?);
            }
        }
        Ok((slot, out))
    }
}
