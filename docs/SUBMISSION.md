# ATOMIQ: submission text

Paste-ready answers for the Superteam Earn form (Long Tail hackathon, Trading & Financial Markets track).
Numbers below are from live runs on 3 Dec 2026; re-check the dashboard before submitting.

---

## Project name

ATOMIQ

## One-liner (under 140 characters)

Finds price gaps in Solana's long tail with CoinGecko data and tests each as a flash-loan trade that reverts if it would lose.

## Links

- **Repo:** https://github.com/Midas3007/ATOMIQ
- **Demo video:** _(add the YouTube/Loom link)_
- **Live demo:** the dashboard runs locally (`./target/release/longtail watch`, then open http://127.0.0.1:8787).
  It is a bot with a local UI, so the track rules ask for the repo link here.

## Short description (about 100 words)

Tokenized stocks, FX stablecoins and mid-cap alts trade in many small Solana pools whose prices drift apart.
ATOMIQ uses CoinGecko's API to find every liquid pool for each asset (31 tokenized stocks, plus FX and alts).
It then reads those pools straight from Solana and compares their live prices. Each gap goes through three
checks before it counts:

1. The spread engine nets out fees, Token-2022 transfer fees, depth and staleness.
2. Jupiter quotes at real sizes.
3. A full atomic transaction (Kamino flash loan, two swaps, repay, Jito tip) is simulated against mainnet.

If the round trip comes back short, the repay fails and everything reverts, so a bad trade costs nothing.

## Who it's for and the problem

Solo traders and small market makers who want to trade the gaps between long-tail Solana pools without
putting capital at risk. Today they face three problems:

- **Too many venues to watch.** One xStock trades on Raydium, Orca, Meteora, Byreal, Hadron and others,
  each with its own price.
- **Indexed prices mislead.** CoinGecko's pool prices are traded prices, while a trade fills at the live
  mid. In testing, NVDAx looked like a 50 bps spread across pools on indexed prices, but the live on-chain
  spread was about 4 bps.
- **Hidden costs eat the edge.** Some pre-IPO tokens charge a 1% fee on every transfer, and a thin
  Meteora bin can show a 200 bps "gap" that isn't really there.

ATOMIQ answers "is this gap real, and would it survive execution?" before any money moves.

## How the CoinGecko API is used

CoinGecko data drives the product. It decides what is scanned, sets the reference prices, and shows
whether a pool is active.

| Endpoint | What ATOMIQ does with it |
|---|---|
| `/coins/markets?category=xstocks-ecosystem`, `tokenized-pre-ipo-stocks`, `ondo-tokenized-assets` | Builds the universe of tokenized stocks automatically. New listings appear without code changes. |
| `/coins/list?include_platform=true` | Resolves each coin to its canonical Solana mint, to avoid copycat tokens. |
| `/onchain/networks/solana/tokens/{mint}/pools` | Lists every pool for each token: DEX, quote token, reserve, 24h volume, swaps in the last hour. Pools are filtered by liquidity and a routable quote. |
| `/onchain/search/pools` | Resolves symbols by volume, and finds the SOL/USDT to USDC rate pools. |
| `/simple/price` | Reference prices for FX and alts. |
| `/onchain/networks/solana/pools/{pool}/trades` | When a signal fires: when each pool last traded and its trades in the past hour, shown next to Jupiter's verdict. |
| Ondo category prices | **Cross-issuer premium tracker:** xStocks (Backed) vs Ondo's version of the same stock, per share, after each token's on-chain multiplier. |

It runs on every CoinGecko tier: Pro/Analyst, the free Demo key, or keyless GeckoTerminal. CoinGecko and
GeckoTerminal attribution appears under every table that shows their data.

## How Solana is used

- **Pools read straight from chain.** ATOMIQ decodes the raw account data of Raydium CLMM pools (and the Byreal
  and PancakeSwap v3 forks), Orca Whirlpool, Meteora DLMM (including bin arrays, for the real bid and ask) and
  Raydium AMM v4 (vault balances). Every decoder is tested against recorded mainnet accounts.
- **Venues without a decoder** (Meteora DAMM, JupLend AMM, ZeroFi, Hadron) are priced from a buy and a sell Jupiter
  quote pinned to that exact pool.
- **Token-2022:** reads scaled-UI multipliers, transfer fees (by epoch), transfer hooks and permanent delegates
  from each mint.
- **Atomic execution:** Kamino flash-borrow and repay instructions are built by hand, with Jupiter swap
  instructions for both legs and a Jito tip. Everything is compiled into one v0 transaction with address lookup
  tables, checked against the 1,232-byte limit, and run through `simulateTransaction` on mainnet.

## Results (honest)

- The universe holds 43 tokens (31 tokenized stocks) across about 165 pools, and every pool has a live price.
- **Jupiter checked 30 signals and rejected all 30.** Two kinds of rejection led to real fixes:
  - **One-sided Meteora bins.** JUP showed +100 to +177 bps that Jupiter priced at a loss. ATOMIQ now builds
    the real bid and ask from the bin arrays. Signals dropped from 19 to 0, and the JUP pool's gap to CoinGecko
    went from +111 to +15 bps.
  - **Transfer fees.** ANTHRP showed a +180 bps edge that Jupiter priced at −2.1%, which is two 1% transfer fees.
    ATOMIQ now reads transfer fees from the mint and charges them on every leg.
- **Atomic safety on mainnet state:** a 100 USDC round trip through USDG was simulated as a full transaction
  (8 to 9 instructions, about 900 bytes, about 130k compute units). It came back $0.026 short, so the flash-loan repay failed
  with "insufficient funds" and the whole transaction reverted.
- **Cross-issuer:** about 23 xStock/Ondo pairs are tracked per share. For example, MCDx traded 70 to 120 bps rich
  to Ondo's version (MCDon) on both the live and CoinGecko measures during the day.

No profitable trade has been found. In the scanned pools, prices were within fees of each other most of the
time. Showing that safely is the point of a scanner that verifies before it trades.

## How risk is handled

- No signal is acted on until three layers agree: the spread engine, Jupiter quotes at a size ladder, and a
  simulated atomic transaction.
- The flash loan means no capital is at risk. A losing round trip reverts.
- Costs are charged in full: pool fees read from chain, the DLMM half-spread, Token-2022 transfer fees, the
  Kamino fee, the Jito tip and the transaction cost.
- Risk flags per token: transfer fee, transfer hook, permanent delegate, scaled-UI multiplier.
- Each signal shows pool activity (last trade, trades per hour), so a stale pool is visible at a glance.
- Suspect gaps are flagged, and tokens Jupiter rejected are held back for 15 minutes unless the edge grows.
- Stock pools are marked when US markets are closed.
- Live trading is switched off for now: every trade is simulated against mainnet state before anything would be
  sent, and sending goes live once the bot wallet is funded. API keys live only in the environment, never in the repo.

## What's next

- Live sending as a Jito bundle from a small funded wallet, behind an explicit flag.
- Native decoders for Meteora DAMM and Raydium CPMM (per-slot prices instead of per-minute).
- CoinGecko WebSocket price triggers to wake the scanner on fast moves.
- An optional on-chain guard program (profit assertion plus conditional tip).

---

## Before you click submit

- [ ] Repo is public (GitHub → Settings → General → Danger Zone → Change visibility → Public).
- [ ] Demo video uploaded (YouTube "Unlisted" works: anyone with the link can view) and link pasted above.
- [ ] No keys in the repo. `.env` is gitignored, and `.env.example` has empty values.
- [ ] README shows 2 to 4 screenshots (it has them in `docs/`).
- [ ] Submitted before **15 Dec 2026, 23:59 UTC**.
