//! Live sending: back-running as Jito bundles.
//!
//! When a signal fires (often right after a big swap knocked one pool off its siblings,
//! see `registry::Jump`), the fast path skips the multi-size Jupiter ladder and goes
//! straight to: quote both legs at one size -> build the atomic flash-loan transaction
//! WITH the on-chain profit guard -> (optional) simulate -> sign -> send as a Jito bundle.
//!
//! Why this can't lose money on a trade: the guard makes the transaction fail unless the
//! round trip nets at least `min_profit_usd` after the tip and fees, and Jito drops a
//! bundle whose transaction fails, so a miss costs nothing (no fee, no tip). The wallet
//! never needs to hold USDC: the size is flash-borrowed from Kamino. It needs SOL only for
//! the fee and tip of bundles that land, and those are paid out of the profit.
//!
//! Sending needs `[live] enabled = true`, `watch --live`, and a keypair file whose public
//! key matches `execution.wallet`. The key is read from a file path in an environment
//! variable and never logged, written or sent anywhere except as a signature.

use crate::config::{Config, LiveConfig};
use crate::executor::{BuildOpts, Executor, Guard, TOKEN_PROGRAM};
use crate::rpc::Rpc;
use crate::spread::Opportunity;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use solana_sdk::{
    hash::Hash,
    pubkey::Pubkey,
    signature::{read_keypair_file, Keypair, Signer},
    transaction::VersionedTransaction,
};
use std::collections::VecDeque;
use std::str::FromStr;
use std::time::{Duration, Instant};

/// Solana base fee for one signature, lamports.
const BASE_FEE_LAMPORTS: u64 = 5_000;

pub fn load_keypair(cfg: &Config) -> Result<Keypair> {
    let path = std::env::var(&cfg.live.keypair_env)
        .with_context(|| format!("set {} to the bot wallet's keypair file path", cfg.live.keypair_env))?;
    let kp = read_keypair_file(&path).map_err(|e| anyhow!("reading keypair file: {e}"))?;
    let want = cfg
        .execution
        .wallet
        .as_deref()
        .filter(|w| !w.is_empty())
        .context("execution.wallet is not set")?;
    if kp.pubkey().to_string() != want {
        bail!(
            "keypair public key {} does not match execution.wallet {want}",
            kp.pubkey()
        );
    }
    Ok(kp)
}

#[derive(Clone)]
pub struct Jito {
    http: reqwest::Client,
    url: String,
}

impl Jito {
    pub fn new(url: &str) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()?,
            url: url.trim_end_matches('/').to_string(),
        })
    }

    async fn call(&self, path: &str, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let v: Value = self
            .http
            .post(format!("{}/{path}", self.url))
            .json(&body)
            .send()
            .await?
            .json()
            .await?;
        if let Some(e) = v.get("error") {
            bail!("jito {method}: {e}");
        }
        Ok(v["result"].clone())
    }

    pub async fn tip_accounts(&self) -> Result<Vec<String>> {
        let r = self.call("getTipAccounts", "getTipAccounts", json!([])).await?;
        Ok(r.as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default())
    }

    /// Submit one signed transaction as a bundle; returns the bundle id.
    pub async fn send_bundle(&self, tx: &VersionedTransaction) -> Result<String> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(bincode::serialize(tx)?);
        let r = self
            .call("bundles", "sendBundle", json!([[b64], {"encoding":"base64"}]))
            .await?;
        r.as_str().map(str::to_string).context("sendBundle returned no id")
    }

    /// "Pending" | "Landed" | "Failed" | "Invalid" (Invalid = unknown or expired)
    pub async fn bundle_status(&self, id: &str) -> Result<(String, Option<u64>)> {
        let r = self
            .call("getInflightBundleStatuses", "getInflightBundleStatuses", json!([[id]]))
            .await?;
        let s = &r["value"][0];
        Ok((
            s["status"].as_str().unwrap_or("Invalid").to_string(),
            s["landed_slot"].as_u64(),
        ))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveReport {
    pub token: String,
    pub token_mint: String,
    pub size_usd: f64,
    /// what happened: below_min | sim_failed | rate_limited | sent | error
    pub outcome: String,
    pub quoted_profit_usd: Option<f64>,
    pub tip_lamports: Option<u64>,
    pub guard_usdc: Option<f64>,
    pub bundle_id: Option<String>,
    /// Jito's final word: Landed | Failed | Invalid | Pending (still unknown after waiting)
    pub bundle_status: Option<String>,
    pub landed_slot: Option<u64>,
    pub signature: Option<String>,
    pub error: Option<String>,
    pub latency_ms: u128,
    pub jump_bps: Option<f64>,
}

pub struct LiveTrader {
    pub cfg: LiveConfig,
    keypair: Keypair,
    jito: Jito,
    sends: VecDeque<Instant>,
    last_topup: Option<Instant>,
}

/// One auto gas top-up attempt (USDC profit -> SOL through Jupiter).
#[derive(Debug, Clone, Serialize)]
pub struct TopUp {
    pub sol_before: f64,
    /// skipped_no_usdc | sent | confirmed | failed | error
    pub outcome: String,
    pub usdc_in: f64,
    pub sol_out_quoted: f64,
    pub signature: Option<String>,
    pub error: Option<String>,
}

/// USDC (raw, 6 decimals) to swap so SOL goes from `sol` back to `target`, with 1% headroom
/// for price and fees, capped at `max_usd`. None when no top-up is due.
pub fn topup_usdc_raw(sol: f64, below: f64, target: f64, sol_usd: f64, max_usd: f64) -> Option<u64> {
    if sol >= below || target <= sol || sol_usd <= 0.0 {
        return None;
    }
    let usd = ((target - sol) * sol_usd * 1.01).min(max_usd);
    Some((usd * 1e6).round() as u64)
}

impl LiveTrader {
    pub fn new(cfg: &Config) -> Result<Self> {
        let keypair = load_keypair(cfg)?;
        Ok(Self {
            cfg: cfg.live.clone(),
            keypair,
            jito: Jito::new(&cfg.live.jito_url)?,
            sends: VecDeque::new(),
            last_topup: None,
        })
    }

    /// Auto gas top-up: if SOL is below `topup_below_sol`, swap USDC profit for SOL back up
    /// to `topup_to_sol`. At most once per `topup_min_interval_secs`. None = nothing to do.
    pub async fn maybe_topup(
        &mut self,
        jup: &crate::jupiter::Jupiter,
        rpc: &Rpc,
        sol_usd: Option<f64>,
    ) -> Option<TopUp> {
        let c = &self.cfg;
        if !c.auto_topup
            || self
                .last_topup
                .is_some_and(|t| t.elapsed() < Duration::from_secs(c.topup_min_interval_secs))
        {
            return None;
        }
        let wallet = self.wallet();
        let sol = match rpc.get_account_full(&wallet.to_string()).await {
            Ok(a) => a.map(|a| a.lamports).unwrap_or(0) as f64 / 1e9,
            Err(e) => {
                tracing::debug!(error = %format_args!("{e:#}"), "top-up balance check");
                return None;
            }
        };
        let amount = topup_usdc_raw(sol, c.topup_below_sol, c.topup_to_sol, sol_usd?, c.topup_max_usd)?;
        self.last_topup = Some(Instant::now());
        let mut t = TopUp {
            sol_before: sol,
            outcome: "error".into(),
            usdc_in: amount as f64 / 1e6,
            sol_out_quoted: 0.0,
            signature: None,
            error: None,
        };
        if let Err(e) = self.do_topup(jup, rpc, amount, &mut t).await {
            t.error = Some(format!("{e:#}"));
        }
        tracing::warn!(sol_before = format!("{sol:.4}"), outcome = %t.outcome, usdc = t.usdc_in,
            sol_out = format!("{:.4}", t.sol_out_quoted), sig = ?t.signature, error = ?t.error, "GAS TOP-UP");
        Some(t)
    }

    async fn do_topup(&self, jup: &crate::jupiter::Jupiter, rpc: &Rpc, amount: u64, t: &mut TopUp) -> Result<()> {
        let wallet = self.wallet();
        let usdc = Pubkey::from_str(crate::dex::USDC)?;
        let ata = crate::executor::ata(&wallet, &usdc, &TOKEN_PROGRAM);
        let have = rpc.token_balance(&ata.to_string()).await?.unwrap_or(0);
        if have < amount {
            t.outcome = "skipped_no_usdc".into();
            t.error = Some(format!("wallet holds {:.2} USDC, top-up needs {:.2}", have as f64 / 1e6, t.usdc_in));
            return Ok(());
        }
        let q = jup.quote(crate::dex::USDC, crate::dex::WSOL, amount, 50, 64).await?;
        t.sol_out_quoted = q.out_amount as f64 / 1e9;
        // Jupiter builds the whole swap (wrapping and unwrapping SOL); we check and sign it.
        let v = jup
            .post(
                "/swap",
                &json!({
                    "quoteResponse": q.raw,
                    "userPublicKey": wallet.to_string(),
                    "wrapAndUnwrapSol": true,
                    "dynamicComputeUnitLimit": true,
                }),
            )
            .await?;
        let b64 = v["swapTransaction"].as_str().context("Jupiter /swap: no transaction")?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
        let tx: VersionedTransaction = bincode::deserialize(&bytes)?;
        // Only sign a transaction that our wallet pays for and is the sole signer of.
        let keys = tx.message.static_account_keys();
        if keys.first() != Some(&wallet) || tx.message.header().num_required_signatures != 1 {
            bail!("Jupiter swap transaction has an unexpected fee payer or signers; not signing");
        }
        let tx = VersionedTransaction::try_new(tx.message, &[&self.keypair])
            .map_err(|e| anyhow!("signing: {e}"))?;
        let raw = base64::engine::general_purpose::STANDARD.encode(bincode::serialize(&tx)?);
        let sig = rpc
            .raw("sendTransaction", json!([raw, {"encoding": "base64", "maxRetries": 3}]))
            .await?;
        let sig = sig.as_str().context("sendTransaction: no signature")?.to_string();
        t.signature = Some(sig.clone());
        t.outcome = "sent".into();
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            if let Ok(s) = rpc.raw("getSignatureStatuses", json!([[sig]])).await {
                let st = &s["value"][0];
                if !st.is_null() {
                    if !st["err"].is_null() {
                        t.outcome = "failed".into();
                        t.error = Some(st["err"].to_string());
                        return Ok(());
                    }
                    if st["confirmationStatus"].as_str().is_some_and(|c| c != "processed") {
                        t.outcome = "confirmed".into();
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    pub fn wallet(&self) -> Pubkey {
        self.keypair.pubkey()
    }

    fn rate_ok(&mut self) -> bool {
        let hour = Duration::from_secs(3600);
        while self.sends.front().is_some_and(|t| t.elapsed() > hour) {
            self.sends.pop_front();
        }
        (self.sends.len() as u32) < self.cfg.max_sends_per_hour
    }

    /// One fast-path attempt for a signal. Never returns Err: failures are in the report.
    pub async fn attempt(
        &mut self,
        ex: &Executor<'_>,
        rpc: &Rpc,
        o: &Opportunity,
        sol_usd: Option<f64>,
        jump_bps: Option<f64>,
    ) -> LiveReport {
        let t0 = Instant::now();
        let size = o
            .est_size_usd
            .unwrap_or(100.0)
            .clamp(50.0, self.cfg.max_trade_usd);
        let mut r = LiveReport {
            token: o.token.clone(),
            token_mint: o.token_mint.clone(),
            size_usd: size,
            outcome: "error".into(),
            quoted_profit_usd: None,
            tip_lamports: None,
            guard_usdc: None,
            bundle_id: None,
            bundle_status: None,
            landed_slot: None,
            signature: None,
            error: None,
            latency_ms: 0,
            jump_bps,
        };
        if let Err(e) = self.try_attempt(ex, rpc, o, size, sol_usd, &mut r).await {
            r.error = Some(format!("{e:#}"));
        }
        r.latency_ms = t0.elapsed().as_millis();
        r
    }

    async fn try_attempt(
        &mut self,
        ex: &Executor<'_>,
        rpc: &Rpc,
        o: &Opportunity,
        size: f64,
        sol_usd: Option<f64>,
        r: &mut LiveReport,
    ) -> Result<()> {
        if !self.rate_ok() {
            r.outcome = "rate_limited".into();
            return Ok(());
        }
        let wallet = self.wallet();
        let usdc = Pubkey::from_str(crate::dex::USDC)?;
        let user_usdc = crate::executor::ata(&wallet, &usdc, &TOKEN_PROGRAM);
        let start = rpc.token_balance(&user_usdc.to_string()).await?.unwrap_or(0);

        // The guard must cover the tip and fee too, so a landed bundle is net positive.
        // The tip depends on the quoted profit, so build once to learn it, then bound it.
        let sol = sol_usd.filter(|p| *p > 0.0);
        let max_tip_usd = sol.map(|p| self.cfg.max_tip_lamports as f64 / 1e9 * p).unwrap_or(0.0);
        let fee_usd = sol.map(|p| BASE_FEE_LAMPORTS as f64 / 1e9 * p).unwrap_or(0.0);
        let opts = BuildOpts {
            guard: Some(Guard {
                start_balance_raw: start,
                // worst case: the largest tip we'd pay, plus fee, plus the minimum
                min_profit_usd: self.cfg.min_profit_usd + max_tip_usd + fee_usd,
            }),
            tip_share_sol_usd: sol.map(|p| (self.cfg.tip_share, p)),
            max_tip_lamports: self.cfg.max_tip_lamports,
        };
        let mut b = ex.build(wallet, &o.token_mint, size, &opts).await?;
        r.quoted_profit_usd = Some(b.quoted_profit_usd);
        r.tip_lamports = Some(b.tip_lamports);
        let tip_usd = sol.map(|p| b.tip_lamports as f64 / 1e9 * p).unwrap_or(0.0);
        let need = self.cfg.min_profit_usd + tip_usd + fee_usd;
        if b.quoted_profit_usd < need {
            r.outcome = "below_min".into();
            return Ok(());
        }
        // Tighten the guard to this bundle's actual tip (the build used the worst case).
        if let Some(g) = b.guard_raw.as_mut() {
            let exact = start + b.amount + b.fee + (need * 1e6).ceil() as u64;
            *g = exact;
            replace_guard(&mut b.ixs, &b.user_usdc, &wallet, exact);
        }
        r.guard_usdc = b.guard_raw.map(|g| g as f64 / 1e6);

        if self.cfg.simulate_before_send {
            let sim = ex.simulate_built(&b, false).await?;
            if !sim.success {
                r.outcome = "sim_failed".into();
                r.error = sim.error;
                return Ok(());
            }
        }

        let bh = rpc.raw("getLatestBlockhash", json!([{"commitment":"confirmed"}])).await?;
        let blockhash = Hash::from_str(
            bh["value"]["blockhash"].as_str().context("no blockhash")?,
        )
        .map_err(|e| anyhow!("bad blockhash: {e}"))?;
        let unsigned = b.compile(blockhash)?;
        let tx = VersionedTransaction::try_new(unsigned.message, &[&self.keypair])
            .map_err(|e| anyhow!("signing: {e}"))?;
        if bincode::serialize(&tx)?.len() > 1232 {
            bail!("transaction too large to send");
        }
        r.signature = tx.signatures.first().map(|s| s.to_string());
        self.sends.push_back(Instant::now());
        let id = self.jito.send_bundle(&tx).await?;
        r.outcome = "sent".into();
        r.bundle_id = Some(id.clone());

        // Wait briefly for Jito's verdict (a bundle lands within a few slots or not at all).
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(800)).await;
            match self.jito.bundle_status(&id).await {
                Ok((s, slot)) => {
                    let done = s != "Pending";
                    r.bundle_status = Some(s);
                    r.landed_slot = slot;
                    if done {
                        break;
                    }
                }
                Err(e) => tracing::debug!(error = %format_args!("{e:#}"), "bundle status"),
            }
        }
        Ok(())
    }
}

/// Swap the guard instruction's amount in place (it is the token-program transfer whose
/// source and destination are both the wallet's USDC account).
fn replace_guard(ixs: &mut [solana_sdk::instruction::Instruction], user_usdc: &Pubkey, owner: &Pubkey, amount: u64) {
    for ix in ixs.iter_mut() {
        if ix.program_id == TOKEN_PROGRAM
            && ix.data.first() == Some(&3)
            && ix.accounts.len() == 3
            && ix.accounts[0].pubkey == *user_usdc
            && ix.accounts[1].pubkey == *user_usdc
        {
            *ix = crate::executor::token_balance_guard(user_usdc, owner, amount);
        }
    }
}

/// Pre-flight for going live: checks everything except sending. Prints a report.
pub async fn live_check(cfg: &Config, rpc: &Rpc, ex: &Executor<'_>, mint: Option<&str>) -> Result<()> {
    let wallet = cfg.execution.wallet.clone().unwrap_or_default();
    println!("bot wallet         {wallet}");
    match load_keypair(cfg) {
        Ok(kp) => println!("keypair            OK, matches the wallet ({})", kp.pubkey()),
        Err(e) => println!("keypair            NOT READY: {e:#}"),
    }
    let sol = match rpc.get_account_full(&wallet).await? {
        Some(a) => a.lamports as f64 / 1e9,
        None => 0.0,
    };
    println!(
        "SOL balance        {sol:.4} SOL{}",
        if sol < 0.01 { "  (needs a little SOL for fees and tips of landed bundles; 0.03 is enough)" } else { "" }
    );
    let usdc = Pubkey::from_str(crate::dex::USDC)?;
    let ata = crate::executor::ata(&Pubkey::from_str(&wallet)?, &usdc, &TOKEN_PROGRAM);
    let bal = rpc.token_balance(&ata.to_string()).await?.unwrap_or(0) as f64 / 1e6;
    println!("USDC balance       {bal:.2} USDC  (none needed: trades are flash-borrowed)");
    let jito = Jito::new(&cfg.live.jito_url)?;
    match jito.tip_accounts().await {
        Ok(t) => println!("Jito block engine  reachable, {} tip accounts", t.len()),
        Err(e) => println!("Jito block engine  NOT reachable: {e:#}"),
    }
    println!(
        "live settings      enabled = {}, max ${:.0}/trade, min profit ${:.2} after tip, tip {:.0}% of profit, {} sends/hour max",
        cfg.live.enabled,
        cfg.live.max_trade_usd,
        cfg.live.min_profit_usd,
        cfg.live.tip_share * 100.0,
        cfg.live.max_sends_per_hour
    );
    if cfg.live.auto_topup {
        println!(
            "gas top-up         on: below {} SOL, swap USDC profit back to {} SOL (max ${:.0}, once per {} min){}",
            cfg.live.topup_below_sol,
            cfg.live.topup_to_sol,
            cfg.live.topup_max_usd,
            cfg.live.topup_min_interval_secs / 60,
            if sol < cfg.live.topup_below_sol && bal < 1.0 { "\n                   (needs USDC profit first: the first SOL comes from you)" } else { "" }
        );
    } else {
        println!("gas top-up         off");
    }
    if let Some(m) = mint {
        println!("\nguarded dry run on {m} ($100, min profit ${:.2}):", cfg.live.min_profit_usd);
        let r = ex
            .simulate_guarded(m, 100.0, false, Some(cfg.live.min_profit_usd))
            .await?;
        println!(
            "  quoted profit ${:+.4}, guard needs {:.4} USDC, result: {}",
            r.quoted_profit_usd,
            r.guard_usdc.unwrap_or(0.0),
            if r.success {
                "would land".to_string()
            } else {
                format!("blocked on-chain ({})", r.error.unwrap_or_default())
            }
        );
    }
    println!("\nNothing was signed or sent.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::token_balance_guard;
    use solana_sdk::instruction::Instruction;

    #[test]
    fn guard_is_a_self_transfer_of_the_exact_amount() {
        let (acct, owner) = (Pubkey::new_unique(), Pubkey::new_unique());
        let ix = token_balance_guard(&acct, &owner, 1_234_567);
        assert_eq!(ix.program_id, TOKEN_PROGRAM);
        assert_eq!(ix.data[0], 3);
        assert_eq!(u64::from_le_bytes(ix.data[1..9].try_into().unwrap()), 1_234_567);
        assert_eq!((ix.accounts[0].pubkey, ix.accounts[1].pubkey), (acct, acct));
        assert!(ix.accounts[2].is_signer && !ix.accounts[2].is_writable);
    }

    #[test]
    fn replace_guard_only_touches_the_guard() {
        let (acct, owner, other) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let mut ixs: Vec<Instruction> = vec![
            token_balance_guard(&other, &owner, 5), // a transfer between other accounts: untouched
            token_balance_guard(&acct, &owner, 999),
        ];
        replace_guard(&mut ixs, &acct, &owner, 42);
        let amt = |ix: &Instruction| u64::from_le_bytes(ix.data[1..9].try_into().unwrap());
        assert_eq!((amt(&ixs[0]), amt(&ixs[1])), (5, 42));
    }

    #[test]
    fn topup_triggers_below_threshold_and_refills_to_target() {
        // 0.012 SOL: above 0.01, nothing to do
        assert_eq!(topup_usdc_raw(0.012, 0.01, 0.03, 200.0, 10.0), None);
        // 0.008 SOL at $200: needs 0.022 SOL = $4.40, +1% = $4.444
        assert_eq!(topup_usdc_raw(0.008, 0.01, 0.03, 200.0, 10.0), Some(4_444_000));
        // empty wallet at a high SOL price: capped at $10
        assert_eq!(topup_usdc_raw(0.0, 0.01, 0.03, 1_000.0, 10.0), Some(10_000_000));
        // no price: never guess
        assert_eq!(topup_usdc_raw(0.0, 0.01, 0.03, 0.0, 10.0), None);
    }

    #[test]
    fn hourly_send_cap_holds() {
        let mut t = LiveTrader {
            cfg: LiveConfig { max_sends_per_hour: 2, ..Default::default() },
            keypair: Keypair::new(),
            jito: Jito::new("http://127.0.0.1:1").unwrap(),
            sends: VecDeque::new(),
            last_topup: None,
        };
        assert!(t.rate_ok());
        t.sends.push_back(Instant::now());
        t.sends.push_back(Instant::now());
        assert!(!t.rate_ok());
    }
}
