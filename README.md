<p align="center"><img src="docs/brand/atomiq-loop.gif" alt="ATOMIQ" width="600"></p>

# ATOMIQ: long-tail atomic arbitrage on Solana

A project for the **Long Tail: A Solana Hackathon** (CoinGecko API × Superteam, Dec 1–15, 2026),
Trading & Financial Markets track.

**Who it's for:** solo traders and small market makers who want to capture price gaps in Solana's long
tail (tokenized stocks, FX stablecoins, liquid alts) without risking capital on a trade that doesn't land.

CoinGecko's on-chain API finds every liquid pool for each asset. ATOMIQ decodes those pools straight from
Solana and prices them against each other in real time. Every signal is then re-checked with real Jupiter
quotes, and survivors are built into **one atomic transaction**: a Kamino flash loan, two swaps, the repay
and a Jito tip. That transaction is simulated against live mainnet state. If the round trip comes back
short, the repay fails and the whole transaction reverts, so a bad trade costs nothing but the attempt.

![dashboard](docs/dashboard.png)

```
CoinGecko API ─────► discovery (categories/symbols → canonical mints → liquid pools, QUOTE/USDC rate pools)
                                 │
Solana RPC (poll / ws) ──► decoders (Raydium CLMM+forks · Orca · Meteora DLMM · Raydium AMM v4) ──► registry
                                 │
                          spread engine (USDC-normalised, fee-netted, depth-sized, market-hours aware)
                                 │  signal
                          Jupiter round-trip verifier (real quotes, size ladder)
                                 │  verified
                          executor: Kamino flash loan + Jupiter legs + Jito tip → v0 tx → mainnet simulation
                                 │
                          dashboard (http://127.0.0.1:8787) · opportunities / verified / simulated .jsonl
```

## Quick start

Needs Rust (https://rustup.rs). **No API keys required**: without keys ATOMIQ uses CoinGecko's keyless
GeckoTerminal tier and Jupiter's keyless host. That mode is slow: the first discovery takes 10–15 minutes
because of the free rate limit, and the stock universe comes from a fixed symbol list instead of CoinGecko categories.

```bash
git clone https://github.com/Midas3007/ATOMIQ && cd ATOMIQ
cp .env.example .env            # optional: add COINGECKO_API_KEY / JUPITER_API_KEY (keys stay in .env, which is gitignored)
cargo build --release
./target/release/longtail watch # open http://127.0.0.1:8787
```

Film: a 108-second explainer in 16:9 and 9:16, made in code with an original score ([docs/film](docs/film)).
Logo files: [docs/brand](docs/brand).

Product demo: a 112-second walkthrough of the live dashboard in 16:9 and 9:16, with captions read from a live capture
and an original lo-fi score ([docs/demo-film](docs/demo-film), script in [docs/DEMO_SCRIPT.md](docs/DEMO_SCRIPT.md)).
See [docs/SUBMISSION.md](docs/SUBMISSION.md) for the link.

**Recommended:** a free CoinGecko Demo key (https://www.coingecko.com/en/api, about 2 minutes to get). Put it in
`.env` with `COINGECKO_TIER=demo` and discovery takes about a minute instead of 10–15. Paid and hackathon keys use
`COINGECKO_TIER=pro`, which is also the `config.toml` default.

```bash
./target/release/longtail discover              # list every pool in the universe (CoinGecko price vs live on-chain price)
./target/release/longtail scan                  # one-shot spread scan
./target/release/longtail scan --verify-top 3   # ... and Jupiter-check the 3 best signals
./target/release/longtail watch                 # continuous: signals → Jupiter → simulation, + dashboard on :8787
./target/release/longtail watch --feed ws       # push updates over accountSubscribe (use a Helius/QuickNode free ws URL)
./target/release/longtail verify-pool <ADDR>    # decode one pool, sanity-check the price
./target/release/longtail roundtrip <MINT>      # Jupiter USDC -> token -> USDC at a ladder of sizes
./target/release/longtail simulate <MINT> --size 500   # build the full flash-loan tx and simulate it on mainnet
```

`RUST_LOG=debug` shows the pools that are skipped and why. `cargo test` runs the decoder tests against
recorded mainnet account fixtures, plus the instruction-layout tests.

## How the CoinGecko API is used

CoinGecko is the discovery and context layer: it decides *what* to watch and supplies the indexed price
each live price is compared against.

| Endpoint | Used for |
|---|---|
| `GET /coins/markets?category=xstocks-ecosystem` (plus `tokenized-pre-ipo-stocks`) | The tokenized-stock universe (about 120 Solana tokens), ranked by 24h volume, top 60 kept, then filtered to those with liquid Solana pools (about 30) |
| `GET /coins/markets?category=ondo-tokenized-assets` (465 Solana tokens, prices only) | The **cross-issuer view**: CoinGecko's aggregate price for Ondo's token for each stock (NVDAon, TSLAon…), the reference each xStock is compared against |
| `GET /coins/list?include_platform=true` | Coin id → Solana mint mapping for those category coins |
| `GET /onchain/search/pools?network=solana` | Resolving symbols (USDT, PYUSD, JUP, JitoSOL…) to canonical mints. The mint with the most **24h volume** wins, which defeats copycat tokens that spoof liquidity |
| `GET /onchain/networks/solana/tokens/{mint}/pools` | Every pool per token: DEX, quote token, reserve, 24h volume, swaps in the last hour, prices. Filtered by liquidity and routable quote (USDC/USDT/SOL) |
| `GET /onchain/networks/solana/trending_pools` | Optional long-tail mode (off by default) |
| `GET /onchain/networks/solana/pools/{pool}/trades` | When a signal fires: when each leg's pool last traded and how many trades in the past hour, shown next to Jupiter's verdict, so a gap on a pool nobody trades is easy to spot |
| Pool `base/quote_token_price_usd`, `reserve_in_usd`, `volume_usd.h24` | The "CG vs chain" gap on the dashboard, liquidity filters, universe ranking |

Discovery refreshes every 5 minutes (`refresh_secs`). Requests are rate-limited client-side and 429s back off.
Without a key the same on-chain endpoints are served from `api.geckoterminal.com/api/v2`.

![universe: every pool per token, priced live](docs/universe.png)

*The universe: tokens from CoinGecko categories, every pool from CoinGecko's on-chain API, priced live from
Solana (◆ = pinned Jupiter quotes). Each venue chip shows the CoinGecko-vs-chain gap and swaps per hour.*

## How Solana is used

* **Pool state, decoded directly:** Raydium CLMM (and its byte-identical forks Byreal and PancakeSwap v3), Orca Whirlpool, Meteora DLMM and Raydium AMM v4 accounts are read with
  `getMultipleAccounts` (or streamed with `accountSubscribe`) and decoded byte by byte into price, fee
  and active liquidity. Offsets are verified against mainnet fixtures in `crates/scanner/tests/fixtures`.
* **Venues without a decoder, priced from pinned Jupiter quotes:** for pools on programs we don't decode
  (Meteora DAMM, JupLend AMM, ZeroFi, Hadron, Orca's legacy swap), the scanner looks up the program's Jupiter
  venue label (`/program-id-to-label`) and, about once a minute, asks Jupiter for a sell and a buy quote at $500
  limited to that venue and to direct routes. A quote counts only if Jupiter routed through exactly that pool
  (`routePlan[].ammKey`); Jupiter filters by venue, not pool, and sometimes picks a sibling pool. Bid and ask
  give the mid and a per-leg cost that includes the venue's fee. These quotes share the verifier's Jupiter
  rate limit. On the dashboard these venues are marked ◆.
* **Fees from chain, not guesses:** Whirlpool `fee_rate`, Raydium `AmmConfig.trade_fee_rate`, the DLMM base fee.
* **Kamino Lend:** the USDC reserve is decoded on-chain (available liquidity, flash-loan fee), and
  `flash_borrow_reserve_liquidity` / `flash_repay_reserve_liquidity` instructions are built by hand.
* **Versioned transactions:** v0 messages with Jupiter's address lookup tables, compute-budget instructions
  and a Jito tip, checked against the 1,232-byte limit, then run through `simulateTransaction`. The USDC
  balance before and after is read from the simulation.
* **Token-2022 awareness:** xStocks use the scaled-UI-amount extension. See the caveats.

## Data attribution

Price and market data provided by [CoinGecko](https://www.coingecko.com/en/api/). On-chain pool data provided by
[GeckoTerminal](https://www.geckoterminal.com). The dashboard shows this attribution next to the data it covers.

## What it scans (and how each makes money)

| Class | Examples | Edge source | Default min net |
|---|---|---|---|
| `stock` | top 60 by volume from CoinGecko categories `xstocks-ecosystem` and `tokenized-pre-ipo-stocks`, about 30 with liquid Solana pools (Ondo's tokens are used as a price reference: their Solana pools are tiny) | Fragmented liquidity across Raydium/Orca/Meteora; pools drift when US markets are closed | 20 bps (60 bps when the market is closed) |
| `fx` | EURC, USDT, PYUSD, USDG | Same stable on many pools, and EURC/USDC vs EURC/SOL triangles. Edges are small but frequent and carry low inventory risk | 4 bps |
| `alt` | JUP, BONK, WIF, JitoSOL, mSOL | Volatile tokens and LST/SOL pools lag one another during fast moves | 25 bps |
| `longtail` | CoinGecko trending pools (opt-in) | New pools are the most mispriced and also the most dangerous (scams, transfer taxes) | 80 bps |

Routes: two pools with the same quote (2 swaps), or a triangular route through a QUOTE/USDC pool (3–4 swaps).
Every route is fee-netted using fees decoded on-chain (Whirlpool `fee_rate`, the DLMM base fee,
Raydium `AmmConfig.trade_fee_rate`).

**Raydium AMM v4 pricing.** The pool account holds no reserves; they sit in two SPL vault accounts that
are read alongside the DLMM bin arrays in one batched call. Price is the reserve ratio net of protocol
fees still in the vaults (`need_take_pnl`), and depth is half the quote reserve per fractional move
(constant product). Only `SwapOnly` pools are priced: with an OpenBook order book, part of the
liquidity sits in orders and the vaults alone would misprice it.

**Meteora DLMM pricing.** Inside a DLMM bin the price is fixed, so the active bin's price is only
executable if that bin holds both tokens. ATOMIQ reads the bin arrays around the active bin (PDA
`["bin_array", pair, index]`, 70 bins each), finds the real bid bin (first with token Y) and ask bin
(first with token X), prices the pool at their mid and charges the half-spread as a cost. Depth is the
liquidity a 1% move crosses. Before this, a JUP/USDC pool with 2% bins and a one-sided active bin
produced phantom 100–170 bps "edges" every few seconds (all rejected by Jupiter). After it, they're gone,
and that pool's gap to CoinGecko's indexed price fell from +111 bps to +15 bps.

## Cross-issuer gap (tokenized-stock premium tracker)

The same stock is tokenized by more than one issuer. ATOMIQ pairs every tracked xStock with Ondo's
token for the same stock (`NVDAx` ↔ `NVDAon`, matched on the ticker) and compares them per share:

* xStock: the median live price across its Solana pools, USDC-normalised.
* Ondo: CoinGecko's aggregate price across all chains. Ondo's Solana liquidity is a few thousand
  dollars, so this is a premium signal, not an atomic arbitrage.
* Both are Token-2022 tokens with a **scaled-UI multiplier** (wallet balance = raw × multiplier = shares,
  used for dividends and splits). CoinGecko and the pools quote per raw token, so each price is divided
  by its own multiplier, read from the mint account on-chain and including scheduled multiplier changes.

Why the multiplier matters: GMEx trades at $25.43 and GMEon at $25.74, a −122 bps raw gap. Their
multipliers are 1.0053 and 1.0171, so per share the gap is about −5 bps. Ignoring the multiplier would
show a fake 1.2% premium. The dashboard shows the raw gap, the per-share gap against the live price,
and a CoinGecko-vs-CoinGecko per-share gap (same source and lag on both sides).

A premium is called only when both per-share measures agree (≥ 20 bps, same sign). Thin xStocks can have a
CoinGecko price far from the live one (KOx: −224 bps), and then the panel says "sources disagree" rather than
picking a side.

![cross-issuer gap](docs/cross-issuer.png)

## Signal → verification pipeline

![Jupiter verdicts and an atomic simulation that reverted](docs/verification.png)

*Every signal so far was rejected by Jupiter at real sizes (left). On the right, a full flash-loan
transaction simulated on mainnet came back short, so the repay failed and everything reverted.*

1. **Scanner** flags a route when the fee-netted mid-price edge beats the class threshold, and for
   CLMM/Whirlpool legs estimates the profit-maximising size from on-chain active liquidity
   (`L·√P/2` per unit price move, so roughly $60k per 1% in the $2.6M NVDAx Raydium pool).
2. **Jupiter verifier** re-checks every signal with real round-trip quotes (USDC → token → USDC, best
   routes, a ladder of sizes) after flash-loan fee and tx cost. Verdicts go to `verified.jsonl`.
3. **Executor** turns a verified round trip into one v0 transaction and simulates it against live
   mainnet state (in `watch`, automatically for every Jupiter-verified signal → `simulated.jsonl`):

   ```
   SetComputeUnitLimit · SetComputeUnitPrice · create USDC ATA (idempotent) · Jupiter setup
   Kamino flash_borrow(USDC) · Jupiter leg 1 (USDC→token) · Jupiter leg 2 (token→USDC)
   Kamino flash_repay(USDC, borrow_index) · SOL tip → Jito tip account
   ```

   * The Kamino USDC reserve (main market) is read on-chain: about $21M available, flash fee **0.1 bps**.
   * Leg 2 sells leg 1's quoted output minus a 2 bps haircut (oracle-priced AMMs reprice every slot).
   * If the round trip comes back short, `flash_repay` fails and **the whole transaction reverts**.
     Keep the bot wallet's USDC at zero and a losing trade cannot touch principal.
   * Until the bot wallet holds SOL, simulations impersonate a funded mainnet account with
     `sigVerify: false`, so nothing is signed or sent until live trading is switched on. `--with-usdc-buffer` picks an account
     that holds USDC so the full success path (repay + tip) can be exercised.

   Verified on mainnet state: typical txs are 9 instructions and 900–1,050 bytes (limit 1,232),
   using 130k–270k CU. Losing round trips revert at the repay as designed. With a USDC buffer the success
   path completes and the measured USDC delta matched the quote to the cent (−$0.4979 vs −$0.4979).

4. **Live back-running (built, switched off by default).** When a big swap moves a pool by `[live] jump_bps`
   (30 bps) in one update, ATOMIQ logs a **price jump**. For 30 seconds, that route skips the verify
   cooldown and the rejection mutes, so it is checked first. With `watch --live` *and* `[live] enabled = true`,
   a signal goes straight to a signed transaction sent to Jito as a bundle:

   * **On-chain profit guard.** Just before `flash_repay`, the transaction makes an SPL Token transfer from the
     wallet's USDC account to itself, for the starting balance plus the loan, the fee and the minimum profit.
     The token program checks the balance before it notices a self-transfer, so the whole transaction fails
     unless the trade made at least `min_profit_usd` after its tip.
     Proven on mainnet state: `simulate <mint> --min-profit=0.05` reverts at the guard (`Custom:1`, insufficient
     funds); `--min-profit=-1` passes.
   * **Jito bundle.** A bundle that fails is dropped, never landed, so a losing attempt costs nothing.
     The tip is a share (`tip_share`, 50%) of the quoted profit, capped by `max_tip_lamports`.
   * **Limits.** At most `max_trade_usd` per trade and `max_sends_per_hour` sends. The keypair is read from the
     file named by `ATOMIQ_KEYPAIR` and must match `execution.wallet`; it is never in the repo.
   * **Pre-flight:** `longtail live-check [mint]` checks the keypair, balances, Jito and settings, then runs a
     guarded dry run. It signs and sends nothing.
   * **Auto gas top-up.** Tips and fees are paid in SOL, but profits land in USDC. When SOL falls below 0.01, the bot
     swaps some of its USDC profit through Jupiter to bring SOL back to 0.03. It spends at most $10 per top-up and
     tops up at most once an hour, and it never touches borrowed funds. Before signing, it checks that Jupiter's
     transaction is paid and signed by the bot wallet alone. Dry run on mainnet state: $4.44 USDC → +0.0779 SOL,
     simulation passed. The first SOL still comes from you.
   * Every attempt is logged to `live.jsonl`, and the dashboard's funnel counts bundles sent and landed.

   Honest limits: Jupiter's free-tier rate limit puts each attempt at about 4–5 s, far slower than
   co-located searchers, so wins will be rare. The public RPC's WebSocket drops 145 subscriptions within seconds,
   so on it, jumps are seen by the 2 s poll feed; a paid RPC with `--feed ws` sees them per slot.
   No bundle has been sent yet.

Early live results: mid-price signals on thin Meteora DLMM pools (JTO, BONK, BRK.Bx) were all
rejected by Jupiter. Their active bins hold little liquidity, so the quoted edge vanishes at any
real size. Stablecoin round trips cost about 0.5 bps, so the flash-loan fee and tx cost decide FX profitability.

## Caveats

* `net_bps` comes from **mid prices** (real bid/ask mid for DLMM), so it ignores price impact. Treat it as an upper bound. That's why
  nothing is acted on until Jupiter quotes at real sizes confirm it and the full transaction simulates.
* Copycat tokens reuse symbols and can spoof `reserve_in_usd` (a fake EURC claimed $430M). Symbols resolve
  by 24h volume, but pin verified mints in `config.toml` (EURC already is).
* CoinGecko's indexed pool prices differ from the live mid (the median gap is about 20 bps, often close to the pool fee,
  consistent with traded prices sitting on one side of mid). In testing, the CoinGecko spread across NVDAx pools looked
  like about 50 bps while the live on-chain spread was about 4 bps. That gap is why the live decoders exist.
* Venues priced from Jupiter quotes (◆) refresh about once a minute, not per slot, and their depth is
  estimated from CoinGecko's reserve as if they were constant-product pools, which understates
  stable-curve pools like Meteora's JitoSOL/SOL. A pool on a program Jupiter doesn't route stays CoinGecko-only.
* **Token-2022 transfer fees are read from each mint and charged on every leg.** Pool fees don't include
  them, and Jupiter quotes do. Pre-IPO tokens carry them: PreStocks' ANTHRP, OPENAI and NEURALINK charge 1% per
  transfer (ANTHRP was 5% two epochs earlier), and tKalshi and tOpenAI charge 0.2%. Before this, ANTHRP showed a +180 bps
  "edge" that Jupiter priced at −2.1%, almost exactly two 1% transfers. The universe table flags transfer
  fees, transfer hooks, permanent delegates and scaled-UI multipliers for every token.
* **Frozen pools.** A pool that stops trading keeps its last price while the market moves, so its on-chain quote can
  look like a large edge nobody can fill. In a 5-hour run on 4 Dec, one JTO route was flagged 23 times as its gap grew
  to 3.5%, and Jupiter rejected every one (about −$0.70 per $100). Pools with no trades in the last hour (CoinGecko's
  `transactions.h1`, refreshed every 5 minutes) are now left out of routing. A pool pair that Jupiter rejects twice in
  a row is muted for 6 hours (`repeat_reject_mute_secs`), even if its edge keeps growing.
* xStocks are Token-2022 tokens. Pool-vs-pool comparisons in raw units are unaffected by the
  scaled-UI-amount multiplier. Any USD-reference check must apply it.
* xStocks are not available to US persons. Check eligibility before trading live.

## Roadmap (hackathon)

- [x] Scanner: CoinGecko discovery, on-chain decoders (fixture-tested), spread engine, poll + ws feeds
- [x] Executor: Jupiter swap instructions for both legs + Kamino `flash_borrow`/`flash_repay` + Jito tip,
      compiled to v0 with ALTs, simulated on mainnet
- [ ] Live sending: sign with the bot keypair, submit as a Jito bundle (off by default)
- [x] Dashboard: live spread radar, Jupiter verdicts, simulations, universe with the CoinGecko vs on-chain gap
- [x] Runs without API keys (keyless CoinGecko/GeckoTerminal + Jupiter fallbacks)
- [x] Cross-issuer view: xStocks vs Ondo per share, Token-2022 multipliers read on-chain
- [ ] Landed bundles (live sending)
- [ ] Optional Pinocchio guard program (profit assertion plus conditional tip)
- [x] Every discovered venue priced live: decoded on-chain, or pinned Jupiter quotes for the rest
- [ ] Native decoders for Raydium CPMM / Meteora DAMM v1 and v2 (per-slot instead of per-minute)
