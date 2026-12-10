# ATOMIQ: submission text

Paste-ready answers for the Superteam Earn form (Long Tail hackathon, Trading & Financial Markets track).
Numbers below are from live runs on 3 Dec 2026; re-check the dashboard before submitting.

---

## The form, field by field

Answers in the order the Superteam Earn form asks. They're plain text, so they paste cleanly into its boxes.

**Link to Your Submission** (the single most useful link):
https://github.com/Midas3007/ATOMIQ
The README links the demo, the film, screenshots and how to run it.

**Tweet Link:** the link to your X post with the 9:16 demo (caption below).

**Public GitHub repository:**
https://github.com/Midas3007/ATOMIQ

**Demo video, up to 3 minutes:** the YouTube link to `atomiq-demo-16x9.mp4` (1:52), set to Unlisted.

**Project name and one-line pitch:**
ATOMIQ: finds price gaps in Solana's long tail with CoinGecko data and tests each as a flash-loan trade that reverts if it would lose.

**What role does Coingecko API play in your project?**
CoinGecko decides what ATOMIQ scans, sets the reference prices, and shows whether a pool is active. The coins/markets endpoint with the xStocks, tokenized pre-IPO and Ondo categories builds the universe of tokenized stocks automatically, so new listings appear without code changes. coins/list with platforms resolves each coin to its real Solana mint and avoids copycats. The on-chain token pools endpoint lists every pool for each token (DEX, reserve, 24h volume, swaps in the last hour), which is how ATOMIQ finds 168 pools across 43 tokens. On-chain search finds the SOL/USDT rate pools, simple/price gives reference prices for FX and alts, and the pool trades endpoint shows when each pool last traded whenever a signal fires. Ondo category prices drive a cross-issuer tracker comparing the same stock from two issuers per share. It works on any tier: Pro, the free Demo key, or keyless GeckoTerminal. CoinGecko and GeckoTerminal are credited under every table that shows their data.

**How does your project use Solana?**
ATOMIQ reads pool accounts straight from Solana mainnet and decodes them itself: Raydium CLMM (plus the Byreal and PancakeSwap forks), Orca Whirlpool, Meteora DLMM (including bin arrays, for the real bid and ask) and Raydium AMM v4. Venues without a decoder are priced from Jupiter quotes pinned to that exact pool. It reads Token-2022 extensions from each mint: transfer fees, transfer hooks, permanent delegates and xStocks share multipliers. Gaps that survive go through Jupiter re-quotes at real size, then become one atomic v0 transaction: a Kamino flash loan, two Jupiter swaps, the repay and a Jito tip. That transaction is simulated on mainnet. If the round trip comes back short, the repay fails and everything reverts, so a losing trade costs nothing. Live trading is switched off for now: every trade is tested before it's sent.

**Team members' X handles:** your own handle(s).

**Any feedback on building with Coingecko API?**
The category endpoints were the best part: one call gives a self-updating list of tokenized stocks. Two things would help bots like this. First, the pool trades endpoint stops at 300 trades, so trades-per-hour on busy pools is a lower bound. A count or a since-timestamp parameter would fix that. Second, on-chain pool prices are last-traded prices, not the current mid, so a quiet pool can look 50 bps off when the live gap is 4 bps. A mid or bid/ask field per pool would save every arbitrage builder from decoding pools themselves.

**Anything Else?**
Brand film (108 s, made in code with an original score): docs/film in the repo. Honest results: Jupiter has rejected every signal so far (54 checked), and the rejections exposed real pricing bugs that are now fixed: one-sided Meteora bins, 1% Token-2022 transfer fees, and a pool whose price froze after it stopped trading. No profitable trade has been found yet. These pools sit within their fees of each other, and showing that safely is the point.

**X caption** (fits the 280-character limit; attach `atomiq-demo-4x5.mp4`, the cut made for feeds). Daily build-in-public posts with images are in `docs/social/POSTS.md`:

> ATOMIQ, my entry for the @coingecko_api x @superteam Long Tail hackathon.
>
> It finds price gaps in Solana's long tail with the CoinGecko API and tests each as a flash-loan trade that reverts if it would lose.
>
> Every gap is checked before a cent moves.
>
> github.com/Midas3007/ATOMIQ

---

## Background (longer versions of the answers above)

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
- **Jupiter checked 54 signals and rejected all 54.** The rejections led to real fixes (the third is the overnight run below):
  - **One-sided Meteora bins.** JUP showed +100 to +177 bps that Jupiter priced at a loss. ATOMIQ now builds
    the real bid and ask from the bin arrays. Signals dropped from 19 to 0, and the JUP pool's gap to CoinGecko
    went from +111 to +15 bps.
  - **Transfer fees.** ANTHRP showed a +180 bps edge that Jupiter priced at −2.1%, which is two 1% transfer fees.
    ATOMIQ now reads transfer fees from the mint and charges them on every leg.
- **Atomic safety on mainnet state:** a 100 USDC round trip through USDG was simulated as a full transaction
  (8 to 9 instructions, about 900 bytes, about 130k compute units). It came back $0.026 short, so the flash-loan repay failed
  with "insufficient funds" and the whole transaction reverted.
- **Overnight run (4 Dec, 5 hours, 342,472 route checks):** one JTO route was flagged 23 times as its gap grew to
  3.5% after costs. Jupiter rejected all 23 (each about −$0.70 per $100): the sell pool had stopped trading and its
  price had frozen. ATOMIQ now skips pools with no trades in the last hour (CoinGecko's `transactions.h1`) and
  mutes a pool pair after two rejections in a row, even if its edge keeps growing.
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
  sent. Live back-running through Jito is built behind `watch --live` plus a config switch, with an on-chain
  profit guard so a losing trade reverts. It stays off until the bot wallet is funded. API keys live only in the environment, never in the repo.

## What's next

- Turn on live back-running (built: price-jump detection, guarded Jito bundles, `watch --live`, `live-check`)
  from a small funded wallet, and measure landing rates.
- A paid RPC with a WebSocket feed, so jumps are seen per slot instead of every 2 s.
- Native decoders for Meteora DAMM and Raydium CPMM (per-slot prices instead of per-minute).
- CoinGecko WebSocket price triggers to wake the scanner on fast moves.
- Pay the Jito tip only on profit, through a tiny on-chain program (the profit guard itself already ships,
  using the SPL Token program).

---

## Before you click submit

- [ ] Repo is public (GitHub → Settings → General → Danger Zone → Change visibility → Public).
- [ ] Demo video uploaded (YouTube "Unlisted" works: anyone with the link can view), under 3 minutes (it's 1:52).
- [ ] X post up with the 9:16 cut, and its link in the Tweet Link field.
- [ ] No keys in the repo. `.env` is gitignored, and `.env.example` has empty values.
- [ ] README shows 2 to 4 screenshots (it has them in `docs/`).
- [ ] Submitted before **15 Dec 2026, 23:59 UTC**.
