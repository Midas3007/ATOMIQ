# ATOMIQ: long-tail atomic arbitrage on Solana

A project for the **Long Tail: A Solana Hackathon** (CoinGecko API × Superteam, Dec 1–15, 2026),
Trading & Financial Markets track.

CoinGecko's on-chain API finds every liquid pool for tokenized stocks, FX stablecoins and
alts. The scanner decodes those pools straight from Solana and prices them against each other in
real time. When a spread beats fees, the executor (next milestone) captures it in **one atomic
transaction**: a Kamino flash loan, two swaps, the repay and a Jito tip. If the edge is gone by the
time it lands, the whole transaction reverts, so we never lose principal.

```
CoinGecko on-chain API ──► discovery (symbols → canonical mints → liquid pools, QUOTE/USDC rate pools)
                                 │
Solana RPC (poll / ws) ──► decoders (Raydium CLMM · Orca Whirlpool · Meteora DLMM) ──► registry
                                 │
                          spread engine (USDC-normalised, fee-netted, market-hours aware)
                                 │
                       opportunities.jsonl ──► executor (Jupiter + Kamino + Jito)  [next]
                                          └──► dashboard                            [next]
```

## Quick start

```bash
cargo build --release
# optional but recommended: the hackathon Analyst key
export COINGECKO_API_KEY=...        # then set tier = "pro" in config.toml

./target/release/longtail discover              # list every pool in the universe
./target/release/longtail scan                  # one-shot: CoinGecko vs live on-chain spreads
./target/release/longtail watch                 # continuous; actionable spreads -> opportunities.jsonl
                                                 #   + live dashboard at http://127.0.0.1:8787 (--no-dashboard to disable)
./target/release/longtail watch --feed ws       # push updates (use a Helius/QuickNode free ws URL)
./target/release/longtail verify-pool <ADDR>    # decode one pool, sanity-check the price
./target/release/longtail roundtrip <MINT>      # Jupiter USDC -> token -> USDC at a ladder of sizes
./target/release/longtail scan --verify-top 3   # also Jupiter-check the 3 best signals
./target/release/longtail simulate <MINT> --size 500   # build the full flash-loan tx and simulate it on mainnet
```

`RUST_LOG=debug` shows the pools that are skipped and why.

## What it scans (and how each makes money)

| Class | Examples | Edge source | Default min net |
|---|---|---|---|
| `stock` | top 60 by volume from CoinGecko categories `xstocks-ecosystem`, `ondo-tokenized-assets`, `tokenized-pre-ipo-stocks` (~590 Solana tokens) | Fragmented liquidity across Raydium/Orca/Meteora; pools drift when US markets are closed | 20 bps (60 bps when the market is closed) |
| `fx` | EURC, USDT, PYUSD, USDG | Same stable on many pools, and EURC/USDC vs EURC/SOL triangles. Edges are small but frequent and carry low inventory risk | 4 bps |
| `alt` | JUP, BONK, WIF, JitoSOL, mSOL | Volatile tokens and LST/SOL pools lag one another during fast moves | 25 bps |
| `longtail` | CoinGecko trending pools (opt-in) | New pools are the most mispriced and also the most dangerous (scams, transfer taxes) | 80 bps |

Routes: two pools with the same quote (2 swaps), or a triangular route through a QUOTE/USDC pool (3–4 swaps).
Every route is fee-netted using fees decoded on-chain (Whirlpool `fee_rate`, the DLMM base fee,
Raydium `AmmConfig.trade_fee_rate`).

## Signal → verification pipeline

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
     `sigVerify: false`. Nothing is signed or sent. `--with-usdc-buffer` picks an account
     that holds USDC so the full success path (repay + tip) can be exercised.

   Verified on mainnet state: typical txs are 9 instructions and 900–1,050 bytes (limit 1,232),
   using 130k–270k CU. Losing round trips revert at the repay as designed. With a USDC buffer the success
   path completes and the measured USDC delta matched the quote to the cent (−$0.4979 vs −$0.4979).

Early live results: mid-price signals on thin Meteora DLMM pools (JTO, BONK, BRK.Bx) were all
rejected by Jupiter. Their active bins hold little liquidity, so the quoted edge vanishes at any
real size. Stablecoin round trips cost about 0.5 bps, so the flash-loan fee and tx cost decide FX profitability.

## Caveats

* `net_bps` comes from **mid prices**, so it ignores price impact. Treat it as an upper bound. The executor
  will size each trade with real Jupiter quotes and simulate it before sending.
* Copycat tokens reuse symbols and can spoof `reserve_in_usd` (a fake EURC claimed $430M). Symbols resolve
  by 24h volume, but pin verified mints in `config.toml` (EURC already is).
* CoinGecko prices lag. In testing, the CoinGecko spread across NVDAx pools looked like about 50 bps while the
  live on-chain spread was about 4 bps. That gap is why the live decoders exist.
* Pools on unsupported programs (Raydium CPMM/AMM v4, Meteora DAMM, forks like Byreal) are
  discovered and shown with CoinGecko prices only; the live engine skips them.
* xStocks are Token-2022 tokens. Pool-vs-pool comparisons in raw units are unaffected by the
  scaled-UI-amount multiplier. Any USD-reference check must apply it.
* xStocks are not available to US persons. Check eligibility before trading live.

## Roadmap (hackathon)

- [x] Scanner: CoinGecko discovery, on-chain decoders (fixture-tested), spread engine, poll + ws feeds
- [x] Executor: Jupiter swap instructions for both legs + Kamino `flash_borrow`/`flash_repay` + Jito tip,
      compiled to v0 with ALTs, simulated on mainnet
- [ ] Live sending: sign with the bot keypair, submit as a Jito bundle (off by default)
- [ ] Dashboard: live spreads, the CoinGecko vs on-chain gap, a cross-issuer view (xStocks vs Ondo), landed bundles
- [ ] Optional Pinocchio guard program (profit assertion plus conditional tip)
- [ ] Decoders for Raydium CPMM / Meteora DAMM v2
