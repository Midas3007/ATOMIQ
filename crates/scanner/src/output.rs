//! Console table + JSONL sink (the JSONL file is what the dashboard will read).

use crate::spread::Opportunity;
use anyhow::Result;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::time::{Duration, Instant};

pub struct Sink {
    path: String,
    dedupe: Duration,
    last: HashMap<String, (Instant, f64)>,
}

impl Sink {
    pub fn new(path: &str, dedupe_secs: u64) -> Self {
        Self {
            path: path.to_string(),
            dedupe: Duration::from_secs(dedupe_secs),
            last: HashMap::new(),
        }
    }

    /// Appends actionable opportunities, deduped per (token, buy, sell) route unless
    /// the edge moved by more than max(5 bps, 15%).
    pub fn record(&mut self, opps: &[Opportunity]) -> Result<Vec<Opportunity>> {
        let mut file = None;
        let mut recorded = Vec::new();
        for o in opps.iter().filter(|o| o.actionable) {
            let key = format!("{}:{}:{}", o.token_mint, o.buy.pool, o.sell.pool);
            if let Some((t, bps)) = self.last.get(&key) {
                // re-record only if the edge moved materially: 5 bps or 15% of it, whichever is larger
                // (a 170 bps edge on a SOL-quoted pool jitters by more than 5 bps every poll)
                if t.elapsed() < self.dedupe
                    && (o.net_bps - bps).abs() < (0.15 * bps.abs()).max(5.0)
                {
                    continue;
                }
            }
            self.last.insert(key, (Instant::now(), o.net_bps));
            let f = match &mut file {
                Some(f) => f,
                None => file.insert(
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&self.path)?,
                ),
            };
            writeln!(f, "{}", serde_json::to_string(o)?)?;
            tracing::info!(
                token = %o.token, class = o.class.as_str(), net_bps = format!("{:.1}", o.net_bps),
                buy = %format!("{}@{} {:.6}", o.buy.quote, o.buy.dex, o.buy.price_usdc),
                sell = %format!("{}@{} {:.6}", o.sell.quote, o.sell.dex, o.sell.price_usdc),
                "OPPORTUNITY"
            );
            recorded.push(o.clone());
        }
        Ok(recorded)
    }
}

pub fn print_table(title: &str, opps: &[Opportunity]) {
    println!("\n== {title} ==");
    if opps.is_empty() {
        println!("  (no token with 2+ priced pools)");
        return;
    }
    println!(
        "  {:<9} {:<8} {:>13} {:<22} {:>13} {:<22} {:>3} {:>7} {:>6} {:>7} {:>6} {:>9} {:>8}  flag",
        "token",
        "class",
        "buy $",
        "buy venue",
        "sell $",
        "sell venue",
        "sw",
        "gross",
        "fees",
        "net",
        "min",
        "size $",
        "profit $"
    );
    for o in opps {
        let flag = if o.suspect {
            "SUSPECT"
        } else if o.actionable {
            "<< GO"
        } else {
            ""
        };
        println!(
            "  {:<9} {:<8} {:>13} {:<22} {:>13} {:<22} {:>3} {:>7.1} {:>6.1} {:>7.1} {:>6.0} {:>9} {:>8}  {}",
            trunc(&o.token, 9),
            o.class.as_str(),
            fmt_px(o.buy.price_usdc),
            trunc(&format!("{}/{}", o.buy.dex, o.buy.quote), 22),
            fmt_px(o.sell.price_usdc),
            trunc(&format!("{}/{}", o.sell.dex, o.sell.quote), 22),
            o.swaps,
            o.gross_bps,
            o.fee_bps,
            o.net_bps,
            o.min_net_bps,
            o.est_size_usd.map_or("?".into(), |s| format!("{s:.0}")),
            o.est_profit_usd.map_or("?".into(), |p| format!("{p:.2}")),
            flag
        );
    }
}

/// Enough significant digits for both $700 stocks and $0.00002 memecoins.
fn fmt_px(x: f64) -> String {
    if x >= 1.0 {
        format!("{x:.4}")
    } else {
        format!("{x:.4e}")
    }
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).chain(std::iter::once('…')).collect()
    }
}
