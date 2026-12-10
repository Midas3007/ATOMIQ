# ATOMIQ product demo: script

The demo (1 min 52 s, in 16:9, 9:16 and 4:5) is one continuous camera move over a capture of the live dashboard,
taken on 3 December 2026. It is built in code in [`demo-film/`](demo-film/): `capture.js` screenshots the
running dashboard and records where each panel sits and the live numbers, `demo.html` draws the film, and
`score.py` synthesises its lo-fi score. Every number in the captions is read from that capture. The captions
carry the whole story, so it works without sound. For a voiceover, read the narration below at a relaxed pace.

| Time | On screen | Caption | Narration |
|---|---|---|---|
| 0:00 | A point of gold light becomes the atom, then the wordmark | ATOMIQ, running live on Solana mainnet. | "This is ATOMIQ, a long-tail arbitrage scanner for Solana." |
| 0:09 | The atom folds into its nucleus and the dashboard grows out of it | | |
| 0:12 | Headline numbers | Every number here is live Solana mainnet data. | "This is the live dashboard. Nothing is mocked." |
| 0:21 | Universe table | CoinGecko builds the universe automatically. | "CoinGecko's API finds the tokens, tokenized stocks and FX stablecoins, and every pool each one trades in." |
| 0:31 | Venue chips, ◆ highlighted | Every pool is priced live, straight from the chain. | "Each pool is priced from Solana itself. Venues with a diamond are priced from Jupiter quotes pinned to that pool." |
| 0:40 | Token flags | Each token is checked on-chain for hidden costs. | "Transfer fees, hooks, delegates and share multipliers are read from the token itself." |
| 0:49 | Pipeline funnel | Every pair of pools is compared after all costs. | "The spread engine compares every pair of pools after every cost. Right now, no route beats the bar: these pools are priced within their fees." |
| 0:57 | Per-token radar | The best route for every token, with every cost shown. | "Each token's best route is shown with its gap, its costs and its net." |
| 1:04 | Jupiter verification | Signals are re-quoted by Jupiter at real size. | "A signal is only a candidate until Jupiter re-quotes it at real size. Each rejection so far fixed a real pricing bug." |
| 1:13 | Atomic simulations | Survivors become one atomic flash-loan transaction. | "Survivors become one transaction: a Kamino flash loan, two swaps, the repay and a Jito tip." |
| 1:19 | Terminal card with the real simulate output | It came back $0.027 short, so the whole thing reverted. | "Simulated on mainnet, this one came back three cents short, so everything reverted. A losing trade costs nothing." |
| 1:28 | Cross-issuer table | The same stock from two issuers, compared per share. | "ATOMIQ also compares the same stock from two issuers, per share." |
| 1:37 | The page folds back into the atom | Every gap is checked before a cent moves. | "Every gap is checked before a cent moves." |
| 1:45 | End card | | |

End card: *Long-tail atomic arbitrage on Solana* · API keys optional: judges can run it in one command · Live
trading switched off for now: every trade is tested before it's sent · Data: CoinGecko API & GeckoTerminal ·
github.com/Midas3007/ATOMIQ.

## Uploading

1. Upload `atomiq-demo-16x9.mp4` to YouTube with visibility set to **Unlisted** (anyone with the link can view
   it). The 4:5 cut is for posts on X and Instagram, and the 9:16 cut for Shorts and Reels.
2. Paste the link into `docs/SUBMISSION.md` and into the submission form.

## Re-rendering

With `longtail watch` running and warmed up (about 3 minutes):

```bash
node docs/demo-film/capture.js docs/demo-film/capture sim_output.txt
python3 docs/demo-film/score.py demo-score.wav
PAGE=docs/demo-film/demo.html node docs/film/render.js wide demo-wide.mp4
docs/film/finish.sh demo-score.wav atomiq-demo-16x9.mp4 demo-wide.mp4
```

`sim_output.txt` is the saved output of `longtail simulate <USDG mint> --size 100 --symbol USDG`. Repeat with `tall` for the 9:16 cut and `feed` for the 4:5 cut.
The older captioned screen recording is still in [`demo/record_demo.js`](demo/record_demo.js).
