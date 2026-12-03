# ATOMIQ demo video: script

The video (about 2 min 26 s) was recorded automatically from the live dashboard by
[`demo/record_demo.js`](demo/record_demo.js). Every number in the captions was read from live data at
recording time. The captions carry the whole story, so it works without sound. To add a voiceover, read
the narration below over it: each block matches one scene, at a relaxed pace.

| Time | On screen | Narration |
|---|---|---|
| 0:00 | Title card | "This is ATOMIQ, built for the CoinGecko and Superteam Long Tail hackathon, Trading and Financial Markets track." |
| 0:07 | "One tokenized stock trades in many small Solana pools…" | "A tokenized stock like NVDAx trades in many small Solana pools at once, and their prices drift apart. The question is whether a gap is real, and whether it would survive execution. ATOMIQ answers that before any money moves." |
| 0:17 | Dashboard overview | "This is the live dashboard, on real mainnet data. Nothing is mocked, and nothing is signed or sent." |
| 0:26 | Universe table | "CoinGecko builds the universe: tokenized stocks from its xStocks and pre-IPO categories, plus FX stablecoins and alts. For each token, CoinGecko's on-chain API lists every pool." |
| 0:36 | Universe, scrolled | "Each pool is then priced live from Solana: Raydium, Orca, Meteora and others, read straight from chain. Venues with a diamond are priced from Jupiter quotes pinned to that pool. Swaps per hour come from CoinGecko." |
| 0:47 | Token flags | "Every token is checked on-chain for risk flags: transfer fees, transfer hooks, permanent delegates, and xStocks' share multipliers." |
| 0:55 | Pipeline funnel | "The spread engine compares every pair of pools in USDC, after pool fees, transfer fees and depth. The funnel shows how many routes it checked, and how close the best one came." |
| 1:05 | Live spread radar | "Since this run started, no route has beaten the bar. These pools are priced within their fees of each other, and saying so honestly is the point." |
| 1:14 | Jupiter verification | "A signal is only a candidate. Jupiter re-quotes it at real sizes, and so far none has survived." |
| 1:23 | Jupiter verification | "Each rejection fixed a real pricing bug: one-sided Meteora bins, and a one percent transfer fee that turned ANTHRP's apparent 180 basis point edge into a 2 percent loss. Both costs are now read from chain." |
| 1:34 | Atomic simulations | "Survivors become one atomic transaction: a Kamino flash loan, two swaps, the repay, and a Jito tip." |
| 1:41 | Terminal: the simulate output | "Here it is, simulated on mainnet. The round trip came back a few cents short…" |
| 1:50 | Terminal: REVERTED, insufficient funds | "…so the flash-loan repay failed, and the whole transaction reverted. A losing trade costs nothing but the attempt." |
| 2:00 | Cross-issuer gap | "As a bonus, ATOMIQ tracks the same stock from two issuers, xStocks against Ondo, per share, after each token's on-chain multiplier, and flags a premium only when both measures agree." |
| 2:14 | Closing card | "ATOMIQ is open source and runs with no API keys. Price data by CoinGecko, on-chain data from GeckoTerminal." |

## Uploading

1. Upload `atomiq-demo.mp4` to YouTube and set visibility to **Unlisted** (anyone with the link can view).
   Loom or X also work.
2. Paste the link into `docs/SUBMISSION.md` and into the submission form.

## Re-recording

With `longtail watch` running, follow the usage notes at the top of `demo/record_demo.js`, then convert:

```bash
ffmpeg -i docs/demo/video/*.webm -c:v libx264 -crf 18 -pix_fmt yuv420p -movflags +faststart atomiq-demo.mp4
```
