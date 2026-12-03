//! Minimal Solana JSON-RPC client: just what the scanner needs, without pulling in
//! the full solana-client dependency tree.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Account {
    pub owner: String,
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
    Ok(Some(Account { owner, data }))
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

    async fn call(&self, method: &str, params: Value) -> Result<(u64, Value)> {
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let v: Value = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("RPC {method}"))?
            .json()
            .await?;
        if let Some(err) = v.get("error") {
            bail!("RPC {method} error: {err}");
        }
        let slot = v["result"]["context"]["slot"].as_u64().unwrap_or(0);
        Ok((slot, v["result"]["value"].clone()))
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
