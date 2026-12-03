//! Websocket feed: `accountSubscribe` on every decodable pool. Each notification is
//! decoded straight into the registry, and the spread engine is woken up.
//! Resubscribes when discovery changes the pool set, and reconnects with backoff.

use crate::registry::Registry;
use crate::rpc::decode_account;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio_tungstenite::{connect_async, tungstenite::Message};

pub async fn run(url: String, reg: Arc<Registry>, wake: Arc<Notify>) {
    let mut backoff = 1u64;
    loop {
        match session(&url, &reg, &wake).await {
            Ok(()) => backoff = 1, // pool set changed: resubscribe immediately
            Err(e) => {
                tracing::warn!(error = %format_args!("{e:#}"), backoff, "websocket session ended");
                tokio::time::sleep(Duration::from_secs(backoff)).await;
                backoff = (backoff * 2).min(30);
            }
        }
    }
}

async fn session(url: &str, reg: &Registry, wake: &Notify) -> Result<()> {
    // wait until discovery has found something to watch
    let addrs = loop {
        let a = reg.live_addresses();
        if !a.is_empty() {
            break a;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let generation = reg.generation.load(Ordering::Relaxed);

    let (mut ws, _) = connect_async(url).await.context("websocket connect")?;
    let mut req_to_addr: HashMap<u64, String> = HashMap::new();
    for (i, a) in addrs.iter().enumerate() {
        let id = i as u64 + 1;
        req_to_addr.insert(id, a.clone());
        let msg = json!({"jsonrpc":"2.0","id":id,"method":"accountSubscribe",
            "params":[a, {"encoding":"base64","commitment":"processed"}]});
        ws.send(Message::Text(msg.to_string())).await?;
    }
    tracing::info!(pools = addrs.len(), "websocket subscribed");

    let mut sub_to_addr: HashMap<u64, String> = HashMap::new();
    let mut check = tokio::time::interval(Duration::from_secs(5));
    let mut ping = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            msg = ws.next() => {
                let msg = match msg {
                    Some(m) => m?,
                    None => anyhow::bail!("websocket closed"),
                };
                let Message::Text(text) = msg else { continue };
                let v: Value = serde_json::from_str(&text)?;
                if let (Some(id), Some(sub)) = (v["id"].as_u64(), v["result"].as_u64()) {
                    if let Some(a) = req_to_addr.get(&id) {
                        sub_to_addr.insert(sub, a.clone());
                    }
                    continue;
                }
                if v["method"] == "accountNotification" {
                    let params = &v["params"];
                    let Some(addr) = params["subscription"].as_u64().and_then(|s| sub_to_addr.get(&s)) else { continue };
                    let slot = params["result"]["context"]["slot"].as_u64().unwrap_or(0);
                    if let Ok(Some(acct)) = decode_account(&params["result"]["value"]) {
                        let kind = reg.pools.get(addr).and_then(|p| p.kind);
                        if let Some(kind) = kind {
                            reg.apply_account(addr, kind, &acct.data, slot);
                            wake.notify_one();
                        }
                    }
                }
            }
            _ = check.tick() => {
                if reg.generation.load(Ordering::Relaxed) != generation {
                    tracing::info!("pool set changed, resubscribing");
                    let _ = ws.close(None).await;
                    return Ok(());
                }
            }
            _ = ping.tick() => {
                ws.send(Message::Ping(Vec::new())).await?;
            }
        }
    }
}
