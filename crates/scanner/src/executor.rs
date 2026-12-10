//! Executor: turns a Jupiter-verified round trip into ONE atomic v0 transaction
//!
//!   [0] SetComputeUnitLimit          [1] SetComputeUnitPrice
//!   [2..] idempotent ATA creation    (USDC + whatever Jupiter needs)
//!   [k]   Kamino flash_borrow(USDC)
//!   [..]  Jupiter leg 1  USDC -> token
//!   [..]  Jupiter leg 2  token -> USDC
//!   [..]  Kamino flash_repay(USDC, borrow_index = k)
//!   [..]  SOL tip to a Jito tip account
//!
//! and simulates it against live mainnet state. If leg 2 returns less than
//! borrow + fee, the repay fails and the whole transaction reverts: with no USDC
//! sitting in the bot wallet, a losing trade can't take principal.
//!
//! Kamino layout (from the published klend IDL, checked on-chain 2026-12-03):
//!   Reserve: lending_market @32, liquidity.mint @128, supply_vault @160,
//!            fee_vault @192, total_available @224 (u64), config.status @4856,
//!            config.fees.flash_loan_fee_sf @4904 (u64, scaled by 2^60)

use crate::config::ExecutionConfig;
use crate::dex::USDC;
use crate::jupiter::{Jupiter, Quote};
use crate::rpc::Rpc;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use solana_sdk::{
    address_lookup_table::AddressLookupTableAccount,
    compute_budget::ComputeBudgetInstruction,
    hash::Hash,
    instruction::{AccountMeta, Instruction},
    message::{v0, VersionedMessage},
    pubkey,
    pubkey::Pubkey,
    signature::Signature,
    transaction::VersionedTransaction,
};
use std::str::FromStr;

pub const KLEND: Pubkey = pubkey!("KLend2g3cP87fffoy8q1mQqGKjrxjC8boSyAYavgmjD");
pub const TOKEN_PROGRAM: Pubkey = pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const ATA_PROGRAM: Pubkey = pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
pub const SYSTEM_PROGRAM: Pubkey = pubkey!("11111111111111111111111111111111");
pub const SYSVAR_INSTRUCTIONS: Pubkey = pubkey!("Sysvar1nstructions1111111111111111111111111");

/// sha256("global:<name>")[..8]
const FLASH_BORROW_DISC: [u8; 8] = [135, 231, 52, 167, 7, 52, 212, 193];
const FLASH_REPAY_DISC: [u8; 8] = [185, 117, 0, 203, 96, 245, 180, 186];

/// Mainnet Jito tip accounts (also served by the block engine's getTipAccounts).
const JITO_TIP_ACCOUNTS: [&str; 8] = [
    "96gYZGLnJYVFmbjzopPSU6QiEV5fGqZNyN9nmNhvrZU5",
    "HFqU5x63VTqvQss8hp11i4wVV8bD44PvwucfZ2bU7gRe",
    "Cw8CFyM9FkoMi7K7Crf6HNQqf4uEMzpKw6QNghXLvLkY",
    "ADaUMid9yfUytqMBgopwjb2DTLSokTSzL1zt6iGPaS49",
    "DfXygSm4jCyNCybVYYK6DwvWqjKee8pbDmJGcLWNDXjh",
    "ADuUkR4vqLUMWXxW9gh6D6L8pMSawimctcNZ5pGwDcEt",
    "DttWaMuVvTiduZRnguLF7jNxTgiMBZ1hyAumKUiL2KRL",
    "3AVi9Tg9Uo68tJfuvoKvqKNWKkC5wPdSSdeBnizKZ6jT",
];

fn pk(s: &str) -> Result<Pubkey> {
    Pubkey::from_str(s).map_err(|e| anyhow!("bad pubkey {s}: {e}"))
}

// ---------------------------------------------------------------- Kamino

#[derive(Debug, Clone, Serialize)]
pub struct KaminoReserve {
    #[serde(serialize_with = "ser_pk")]
    pub address: Pubkey,
    #[serde(serialize_with = "ser_pk")]
    pub market: Pubkey,
    #[serde(serialize_with = "ser_pk")]
    pub mint: Pubkey,
    #[serde(serialize_with = "ser_pk")]
    pub supply_vault: Pubkey,
    #[serde(serialize_with = "ser_pk")]
    pub fee_vault: Pubkey,
    pub available_raw: u64,
    /// fraction, e.g. 0.00001 = 0.1 bps
    pub flash_fee: f64,
    pub status: u8,
}

fn ser_pk<S: serde::Serializer>(p: &Pubkey, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&p.to_string())
}

impl KaminoReserve {
    pub fn decode(address: Pubkey, owner: &str, d: &[u8]) -> Result<Self> {
        if owner != KLEND.to_string() {
            bail!("{address} is not a Kamino account (owner {owner})");
        }
        if d.len() < 4912 {
            bail!("reserve account too short: {}", d.len());
        }
        let key = |o: usize| Pubkey::new_from_array(d[o..o + 32].try_into().unwrap());
        let u64_at = |o: usize| u64::from_le_bytes(d[o..o + 8].try_into().unwrap());
        Ok(Self {
            address,
            market: key(32),
            mint: key(128),
            supply_vault: key(160),
            fee_vault: key(192),
            available_raw: u64_at(224),
            flash_fee: u64_at(4904) as f64 / (1u128 << 60) as f64,
            status: d[4856],
        })
    }

    pub async fn load(rpc: &Rpc, address: &str) -> Result<Self> {
        let a = rpc
            .get_account(address)
            .await?
            .ok_or_else(|| anyhow!("Kamino reserve {address} not found"))?;
        Self::decode(pk(address)?, &a.owner, &a.data)
    }

    pub fn market_authority(&self) -> Pubkey {
        Pubkey::find_program_address(&[b"lma", self.market.as_ref()], &KLEND).0
    }

    fn accounts(&self, user: Pubkey, user_ata: Pubkey) -> Vec<AccountMeta> {
        vec![
            AccountMeta::new_readonly(user, true),
            AccountMeta::new_readonly(self.market_authority(), false),
            AccountMeta::new_readonly(self.market, false),
            AccountMeta::new(self.address, false),
            AccountMeta::new_readonly(self.mint, false),
            AccountMeta::new(self.supply_vault, false),
            AccountMeta::new(user_ata, false),
            AccountMeta::new(self.fee_vault, false),
            // optional referrer accounts: Anchor's "None" is the program id
            AccountMeta::new_readonly(KLEND, false),
            AccountMeta::new_readonly(KLEND, false),
            AccountMeta::new_readonly(SYSVAR_INSTRUCTIONS, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ]
    }

    pub fn flash_borrow(&self, user: Pubkey, user_ata: Pubkey, amount: u64) -> Instruction {
        let mut data = FLASH_BORROW_DISC.to_vec();
        data.extend_from_slice(&amount.to_le_bytes());
        Instruction {
            program_id: KLEND,
            accounts: self.accounts(user, user_ata),
            data,
        }
    }

    pub fn flash_repay(
        &self,
        user: Pubkey,
        user_ata: Pubkey,
        amount: u64,
        borrow_index: u8,
    ) -> Instruction {
        let mut data = FLASH_REPAY_DISC.to_vec();
        data.extend_from_slice(&amount.to_le_bytes());
        data.push(borrow_index);
        Instruction {
            program_id: KLEND,
            accounts: self.accounts(user, user_ata),
            data,
        }
    }

    /// Fee Kamino will charge on `amount` (rounded up, like the program).
    pub fn fee_raw(&self, amount: u64) -> u64 {
        (amount as f64 * self.flash_fee).ceil() as u64
    }
}

// ---------------------------------------------------------------- helpers

pub fn ata(owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[owner.as_ref(), token_program.as_ref(), mint.as_ref()],
        &ATA_PROGRAM,
    )
    .0
}

pub fn create_ata_idempotent(
    payer: &Pubkey,
    owner: &Pubkey,
    mint: &Pubkey,
    token_program: &Pubkey,
) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(ata(owner, mint, token_program), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![1], // CreateIdempotent
    }
}

fn system_transfer(from: &Pubkey, to: &Pubkey, lamports: u64) -> Instruction {
    let mut data = 2u32.to_le_bytes().to_vec(); // SystemInstruction::Transfer
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![AccountMeta::new(*from, true), AccountMeta::new(*to, false)],
        data,
    }
}

pub fn parse_ix(v: &Value) -> Result<Instruction> {
    let program_id = pk(v["programId"]
        .as_str()
        .ok_or_else(|| anyhow!("ix without programId"))?)?;
    let accounts = v["accounts"]
        .as_array()
        .ok_or_else(|| anyhow!("ix without accounts"))?
        .iter()
        .map(|a| {
            let key = pk(a["pubkey"].as_str().unwrap_or_default())?;
            let signer = a["isSigner"].as_bool().unwrap_or(false);
            Ok(if a["isWritable"].as_bool().unwrap_or(false) {
                AccountMeta::new(key, signer)
            } else {
                AccountMeta::new_readonly(key, signer)
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(v["data"].as_str().unwrap_or_default())
        .context("ix data")?;
    Ok(Instruction {
        program_id,
        accounts,
        data,
    })
}

pub struct SwapIxs {
    pub setup: Vec<Instruction>,
    pub swap: Instruction,
    pub cleanup: Option<Instruction>,
    pub alts: Vec<String>,
}

impl Jupiter {
    pub async fn swap_instructions(&self, quote: &Quote, user: &Pubkey) -> Result<SwapIxs> {
        let body = json!({
            "quoteResponse": quote.raw,
            "userPublicKey": user.to_string(),
            "wrapAndUnwrapSol": false,
            "dynamicComputeUnitLimit": false,
        });
        let v = self.post("/swap-instructions", &body).await?;
        if let Some(e) = v.get("error") {
            bail!("Jupiter swap-instructions: {e}");
        }
        Ok(SwapIxs {
            setup: v["setupInstructions"]
                .as_array()
                .map(|a| a.iter().map(parse_ix).collect::<Result<Vec<_>>>())
                .transpose()?
                .unwrap_or_default(),
            swap: parse_ix(&v["swapInstruction"])?,
            cleanup: match &v["cleanupInstruction"] {
                Value::Null => None,
                c => Some(parse_ix(c)?),
            },
            alts: v["addressLookupTableAddresses"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

async fn load_alts(rpc: &Rpc, addrs: &[String]) -> Result<Vec<AddressLookupTableAccount>> {
    if addrs.is_empty() {
        return Ok(vec![]);
    }
    let (_, accts) = rpc.get_multiple(addrs).await?;
    let mut out = Vec::new();
    for (a, acct) in addrs.iter().zip(accts) {
        let Some(acct) = acct else { continue };
        // LookupTableMeta is 56 bytes, then raw 32-byte addresses
        let addresses = acct.data[56.min(acct.data.len())..]
            .chunks_exact(32)
            .map(|c| Pubkey::new_from_array(c.try_into().unwrap()))
            .collect();
        out.push(AddressLookupTableAccount {
            key: pk(a)?,
            addresses,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- build + simulate

#[derive(Debug, Clone, Serialize)]
pub struct SimReport {
    pub token_mint: String,
    pub size_usd: f64,
    pub wallet: String,
    pub impersonated: bool,
    pub quoted_profit_usd: f64,
    pub kamino_fee_usd: f64,
    pub tip_lamports: u64,
    pub instructions: usize,
    pub tx_bytes: usize,
    pub fits: bool,
    pub success: bool,
    pub error: Option<String>,
    pub units_consumed: Option<u64>,
    pub usdc_delta: Option<f64>,
    pub logs_tail: Vec<String>,
    pub leg1_route: Vec<String>,
    pub leg2_route: Vec<String>,
    /// USDC the on-chain profit guard required before the repay (None = no guard)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guard_usdc: Option<f64>,
}

pub struct Executor<'a> {
    pub cfg: &'a ExecutionConfig,
    pub rpc: &'a Rpc,
    pub jup: &'a Jupiter,
    pub reserve: KaminoReserve,
}

impl<'a> Executor<'a> {
    pub async fn new(cfg: &'a ExecutionConfig, rpc: &'a Rpc, jup: &'a Jupiter) -> Result<Self> {
        let reserve = KaminoReserve::load(rpc, &cfg.kamino_usdc_reserve).await?;
        if reserve.mint.to_string() != USDC {
            bail!("configured Kamino reserve is not USDC");
        }
        Ok(Self {
            cfg,
            rpc,
            jup,
            reserve,
        })
    }

    /// The bot wallet if it can pay fees, otherwise (simulation only) a funded
    /// mainnet account. Simulation runs with sigVerify off: nothing is signed or sent.
    pub async fn sim_wallet(&self, need_usdc: bool) -> Result<(Pubkey, bool)> {
        if need_usdc {
            return Ok((self.find_funded_account(true).await?, true));
        }
        if let Some(w) = self.cfg.wallet.as_deref().filter(|w| !w.is_empty()) {
            let wallet = pk(w)?;
            if let Some(a) = self.rpc.get_account_full(w).await? {
                if a.lamports >= 10_000_000 {
                    return Ok((wallet, false));
                }
            }
            tracing::info!("bot wallet has < 0.01 SOL; simulating as a funded mainnet account");
        }
        Ok((self.find_funded_account(false).await?, true))
    }

    /// A funded system account to impersonate for simulation: the configured
    /// `sim_payer`, else the fee payer of a recent transaction touching the Kamino
    /// USDC reserve (two light RPC calls per candidate).
    /// With `need_usdc`, the account must also hold >= $5 USDC in its ATA, so a losing
    /// round trip's repay is covered from its balance and the success path can be
    /// exercised end to end (test mode only).
    async fn find_funded_account(&self, need_usdc: bool) -> Result<Pubkey> {
        if !need_usdc {
            if let Some(p) = self.cfg.sim_payer.as_deref().filter(|p| !p.is_empty()) {
                return pk(p);
            }
        }
        let sigs = self
            .rpc
            .raw(
                "getSignaturesForAddress",
                json!([self.reserve.address.to_string(), {"limit": 25}]),
            )
            .await?;
        for sig in sigs.as_array().into_iter().flatten() {
            if !sig["err"].is_null() {
                continue;
            }
            let Some(sig) = sig["signature"].as_str() else {
                continue;
            };
            // newer transaction versions exist on mainnet; ask for them, and skip any this
            // RPC can't serve rather than giving up on the search
            let Ok(tx) = self
                .rpc
                .raw(
                    "getTransaction",
                    json!([sig, {"encoding":"json","maxSupportedTransactionVersion":1}]),
                )
                .await
            else {
                continue;
            };
            let Some(payer) = tx["transaction"]["message"]["accountKeys"][0].as_str() else {
                continue;
            };
            if let Some(a) = self.rpc.get_account_full(payer).await? {
                if a.owner == SYSTEM_PROGRAM.to_string() && a.lamports >= 50_000_000 {
                    if need_usdc {
                        let usdc_ata = ata(&pk(payer)?, &pk(USDC)?, &TOKEN_PROGRAM);
                        let bal = self
                            .rpc
                            .token_balance(&usdc_ata.to_string())
                            .await?
                            .unwrap_or(0);
                        if bal < 5_000_000 {
                            continue;
                        }
                    }
                    tracing::info!(%payer, sol = a.lamports as f64 / 1e9, "simulating as recent Kamino user");
                    return pk(payer);
                }
            }
        }
        bail!("no funded account found for simulation; set execution.sim_payer")
    }

    /// Quote both legs and assemble the atomic transaction for `wallet` (not compiled).
    pub async fn build(&self, wallet: Pubkey, token: &str, size_usd: f64, opts: &BuildOpts) -> Result<Built> {
        let usdc = pk(USDC)?;
        let user_usdc = ata(&wallet, &usdc, &TOKEN_PROGRAM);
        let amount = (size_usd * 1e6).round() as u64;
        if amount > self.reserve.available_raw {
            bail!(
                "Kamino reserve only has {} USDC available",
                self.reserve.available_raw / 1_000_000
            );
        }
        let fee = self.reserve.fee_raw(amount);

        // Leg 1 swaps the borrowed USDC; leg 2 sells leg 1's quoted output minus a tiny
        // haircut. Oracle-priced venues (GoonFi, SolFi, ...) reprice every slot, so leg 1
        // can deliver a hair less than quoted; the haircut absorbs that. If it delivers
        // much less, leg 2 fails and the whole tx reverts, which costs nothing. Selling
        // only the slippage-adjusted minimum would strand the whole slippage buffer.
        let ex = self.cfg;
        let q1 = self
            .jup
            .quote(USDC, token, amount, ex.slippage_bps, ex.max_accounts_per_leg)
            .await?;
        let leg2_in = (q1.out_amount as f64 * (1.0 - ex.leg2_haircut_bps / 1e4)).floor() as u64;
        let q2 = self
            .jup
            .quote(token, USDC, leg2_in, ex.slippage_bps, ex.max_accounts_per_leg)
            .await?;
        let quoted_profit_usd = (q2.out_amount as f64 - amount as f64 - fee as f64) / 1e6;

        // Jito tip: a share of the quoted profit (bigger tips land more often), within bounds.
        let tip_lamports = match opts.tip_share_sol_usd {
            Some((share, sol_usd)) if quoted_profit_usd > 0.0 && sol_usd > 0.0 => {
                ((quoted_profit_usd * share / sol_usd * 1e9) as u64).clamp(ex.tip_lamports, opts.max_tip_lamports.max(ex.tip_lamports))
            }
            _ => ex.tip_lamports,
        };

        let s1 = self.jup.swap_instructions(&q1, &wallet).await?;
        let s2 = self.jup.swap_instructions(&q2, &wallet).await?;

        let mut ixs = vec![
            ComputeBudgetInstruction::set_compute_unit_limit(ex.compute_unit_limit),
            ComputeBudgetInstruction::set_compute_unit_price(ex.compute_unit_price_micro_lamports),
            create_ata_idempotent(&wallet, &wallet, &usdc, &TOKEN_PROGRAM),
        ];
        for ix in s1.setup.into_iter().chain(s2.setup) {
            if !ixs.contains(&ix) {
                ixs.push(ix);
            }
        }
        let borrow_index = ixs.len() as u8;
        ixs.push(self.reserve.flash_borrow(wallet, user_usdc, amount));
        ixs.push(s1.swap);
        ixs.extend(s1.cleanup);
        ixs.push(s2.swap);
        ixs.extend(s2.cleanup);
        // Profit guard: a USDC transfer to ourselves of (balance before + borrowed + fee +
        // minimum profit). The token program checks the balance before it notices source ==
        // destination, so this fails, and the whole transaction with it, unless the round
        // trip really brought back at least that much. Nothing moves when it passes.
        let mut guard_raw = None;
        if let Some(g) = &opts.guard {
            let min_raw = (g.min_profit_usd * 1e6).ceil() as i64;
            let need = ((g.start_balance_raw + amount + fee) as i64 + min_raw).max(0) as u64;
            guard_raw = Some(need);
            ixs.push(token_balance_guard(&user_usdc, &wallet, need));
        }
        ixs.push(self.reserve.flash_repay(wallet, user_usdc, amount, borrow_index));
        let tip_to = pk(JITO_TIP_ACCOUNTS[rand_index(JITO_TIP_ACCOUNTS.len())])?;
        ixs.push(system_transfer(&wallet, &tip_to, tip_lamports));

        let mut alt_addrs = s1.alts;
        for a in s2.alts {
            if !alt_addrs.contains(&a) {
                alt_addrs.push(a);
            }
        }
        let alts = load_alts(self.rpc, &alt_addrs).await?;
        Ok(Built {
            wallet,
            user_usdc,
            token_mint: token.to_string(),
            size_usd,
            amount,
            fee,
            quoted_profit_usd,
            tip_lamports,
            guard_raw,
            ixs,
            alts,
            leg1_route: q1.route,
            leg2_route: q2.route,
        })
    }

    /// Simulate a built transaction against live mainnet state (sigVerify off).
    pub async fn simulate_built(&self, b: &Built, impersonated: bool) -> Result<SimReport> {
        let tx = b.compile(Hash::default())?;
        let bytes = bincode::serialize(&tx)?;
        let tx_bytes = bytes.len();
        let pre = self
            .rpc
            .token_balance(&b.user_usdc.to_string())
            .await?
            .unwrap_or(0);
        let sim = self
            .rpc
            .raw(
                "simulateTransaction",
                json!([
                    base64::engine::general_purpose::STANDARD.encode(&bytes),
                    {"encoding":"base64","sigVerify":false,"replaceRecentBlockhash":true,
                     "commitment":"processed",
                     "accounts":{"encoding":"base64","addresses":[b.user_usdc.to_string()]}}
                ]),
            )
            .await;

        let mut report = SimReport {
            token_mint: b.token_mint.clone(),
            size_usd: b.size_usd,
            wallet: b.wallet.to_string(),
            impersonated,
            quoted_profit_usd: b.quoted_profit_usd,
            kamino_fee_usd: b.fee as f64 / 1e6,
            tip_lamports: b.tip_lamports,
            instructions: b.ixs.len(),
            tx_bytes,
            fits: tx_bytes <= 1232,
            success: false,
            error: None,
            units_consumed: None,
            usdc_delta: None,
            logs_tail: vec![],
            leg1_route: b.leg1_route.clone(),
            leg2_route: b.leg2_route.clone(),
            guard_usdc: b.guard_raw.map(|g| g as f64 / 1e6),
        };
        match sim {
            Err(e) => report.error = Some(e.to_string()),
            Ok(v) => {
                let val = &v["value"];
                report.units_consumed = val["unitsConsumed"].as_u64();
                let logs: Vec<String> = val["logs"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|l| l.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                report.logs_tail = logs.iter().rev().take(6).rev().cloned().collect();
                if val["err"].is_null() {
                    report.success = true;
                    if let Some(post) = val["accounts"][0]
                        .as_object()
                        .and_then(|a| a["data"][0].as_str())
                        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
                        .filter(|d| d.len() >= 72)
                        .map(|d| u64::from_le_bytes(d[64..72].try_into().unwrap()))
                    {
                        report.usdc_delta = Some((post as f64 - pre as f64) / 1e6);
                    }
                } else {
                    report.error = Some(val["err"].to_string());
                }
            }
        }
        Ok(report)
    }

    pub async fn simulate(
        &self,
        token: &str,
        size_usd: f64,
        with_usdc_buffer: bool,
    ) -> Result<SimReport> {
        self.simulate_guarded(token, size_usd, with_usdc_buffer, None).await
    }

    /// Like `simulate`, optionally with the on-chain profit guard set to `min_profit_usd`.
    pub async fn simulate_guarded(
        &self,
        token: &str,
        size_usd: f64,
        with_usdc_buffer: bool,
        min_profit_usd: Option<f64>,
    ) -> Result<SimReport> {
        let (wallet, impersonated) = self.sim_wallet(with_usdc_buffer).await?;
        let guard = match min_profit_usd {
            Some(m) => {
                let user_usdc = ata(&wallet, &pk(USDC)?, &TOKEN_PROGRAM);
                let start = self.rpc.token_balance(&user_usdc.to_string()).await?.unwrap_or(0);
                Some(Guard { start_balance_raw: start, min_profit_usd: m })
            }
            None => None,
        };
        let b = self
            .build(wallet, token, size_usd, &BuildOpts { guard, ..Default::default() })
            .await?;
        self.simulate_built(&b, impersonated).await
    }
}

/// Minimum USDC the round trip must leave in the wallet before the repay.
#[derive(Debug, Clone, Copy)]
pub struct Guard {
    pub start_balance_raw: u64,
    /// Can be negative in tests (a guard that is meant to pass on a losing round trip).
    pub min_profit_usd: f64,
}

#[derive(Debug, Clone, Default)]
pub struct BuildOpts {
    pub guard: Option<Guard>,
    /// (share of quoted profit paid as the Jito tip, SOL price in USD)
    pub tip_share_sol_usd: Option<(f64, f64)>,
    pub max_tip_lamports: u64,
}

/// An assembled atomic round trip, ready to compile against a blockhash.
pub struct Built {
    pub wallet: Pubkey,
    pub user_usdc: Pubkey,
    pub token_mint: String,
    pub size_usd: f64,
    pub amount: u64,
    pub fee: u64,
    pub quoted_profit_usd: f64,
    pub tip_lamports: u64,
    pub guard_raw: Option<u64>,
    pub ixs: Vec<Instruction>,
    pub alts: Vec<AddressLookupTableAccount>,
    pub leg1_route: Vec<String>,
    pub leg2_route: Vec<String>,
}

impl Built {
    /// Unsigned v0 transaction (placeholder signatures) against `blockhash`.
    pub fn compile(&self, blockhash: Hash) -> Result<VersionedTransaction> {
        let msg = v0::Message::try_compile(&self.wallet, &self.ixs, &self.alts, blockhash)
            .map_err(|e| anyhow!("compile v0 message: {e}"))?;
        let n_sigs = msg.header.num_required_signatures as usize;
        Ok(VersionedTransaction {
            signatures: vec![Signature::default(); n_sigs],
            message: VersionedMessage::V0(msg),
        })
    }
}

/// SPL Token `Transfer` of `amount` from `account` to itself, signed by `owner`. The token
/// program rejects it with InsufficientFunds when the balance is below `amount`, and does
/// nothing otherwise, so it works as an on-chain "balance >= amount" assertion.
pub fn token_balance_guard(account: &Pubkey, owner: &Pubkey, amount: u64) -> Instruction {
    let mut data = vec![3u8]; // TokenInstruction::Transfer
    data.extend_from_slice(&amount.to_le_bytes());
    Instruction {
        program_id: TOKEN_PROGRAM,
        accounts: vec![
            AccountMeta::new(*account, false),
            AccountMeta::new(*account, false),
            AccountMeta::new_readonly(*owner, true),
        ],
        data,
    }
}

fn rand_index(n: usize) -> usize {
    (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0) as usize)
        % n
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn anchor_discriminators() {
        for (name, disc) in [
            ("flash_borrow_reserve_liquidity", FLASH_BORROW_DISC),
            ("flash_repay_reserve_liquidity", FLASH_REPAY_DISC),
        ] {
            let h = Sha256::digest(format!("global:{name}").as_bytes());
            assert_eq!(&h[..8], &disc, "{name}");
        }
    }

    #[test]
    fn usdc_ata_derivation() {
        // well-known: ATA program derivation is deterministic
        let owner = pk("BZGiCXfLFy7RM2qfd8E53gW7Pnns81g1YDmhVaRU8qGg").unwrap();
        let a = ata(&owner, &pk(USDC).unwrap(), &TOKEN_PROGRAM);
        assert_ne!(a, owner);
        assert!(!a.is_on_curve());
    }

    #[test]
    fn repay_carries_borrow_index() {
        let r = KaminoReserve {
            address: Pubkey::new_unique(),
            market: Pubkey::new_unique(),
            mint: pk(USDC).unwrap(),
            supply_vault: Pubkey::new_unique(),
            fee_vault: Pubkey::new_unique(),
            available_raw: 0,
            flash_fee: 0.00001,
            status: 0,
        };
        let u = Pubkey::new_unique();
        let ix = r.flash_repay(u, u, 1_000_000, 3);
        assert_eq!(ix.data.len(), 8 + 8 + 1);
        assert_eq!(*ix.data.last().unwrap(), 3);
        assert_eq!(ix.accounts.len(), 12);
        assert_eq!(r.fee_raw(1_000_000_000), 10_000); // $1000 -> $0.01
    }
}
