# Daily posts for X

Build-in-public posts for the run-up to submission, one a day. Each pairs a caption with a card in this folder
(1080×1350, the 4:5 size that shows largest in the X feed). Every number on the cards comes from the live
capture (3 Dec) or from `verified.jsonl` (3–4 Dec). The hackathon page asks you to tag **@coingecko_api** and
**@superteam**, and every post does. All captions fit X's 280-character limit.

Tip: post the 4:5 demo video (`atomiq-demo-4x5.mp4`) as a reply to Day 1, or with Day 9.

Re-render the cards after a new capture: `node docs/social/render.js`.

## Thu 4 Dec · `day-1.png` (245 characters)

```
Building ATOMIQ for the @coingecko_api x @superteam Long Tail hackathon.

It scans small Solana pools for price gaps, then proves each one before a cent moves: real quotes, then an all-or-nothing flash-loan trade.

Building in public from today.
```

## Fri 5 Dec · `day-2.png` (237 characters)

```
Day 2: the problem.

One tokenized stock can trade in six small Solana pools at once, each with its own price. That gap looks like free money.

Most of the time it isn't. ATOMIQ's job is to tell the difference.

@coingecko_api @superteam
```

## Sat 6 Dec · `day-3.png` (246 characters)

```
Day 3: no hand-made token lists.

The @coingecko_api category endpoints give ATOMIQ every tokenized stock, and the on-chain API lists every pool each one trades in.

43 tokens, 31 stocks, 168 pools, and new listings join on their own.

@superteam
```

## Sun 7 Dec · `day-4.png` (251 characters)

```
Day 4: a lesson from testing.

NVDAx looked 50 bps apart across pools on last-traded prices. Read live from the chain, it was about 4.

So ATOMIQ uses @coingecko_api to find pools, then decodes each pool's live state on Solana to price it.

@superteam
```

## Mon 8 Dec · `day-5.png` (247 characters)

```
Day 5: every signal gets a second opinion.

Before ATOMIQ trusts a gap, Jupiter re-quotes the full round trip at real sizes.

54 checked. 0 survived. The rejections taught me a lot (one was a hidden 1% transfer fee).

@coingecko_api @superteam
```

## Tue 9 Dec · `day-6.png` (263 characters)

```
Day 6: a losing trade costs nothing.

Survivors become one Solana transaction: flash loan, buy, sell, repay. If it comes back short, the repay fails and everything reverts.

This real mainnet simulation came back $0.027 short. Reverted.

@coingecko_api @superteam
```

## Wed 10 Dec · `day-7.png` (242 characters)

```
Day 7: I left ATOMIQ scanning overnight.

One JTO pool showed a gap that grew to 3.5%. Jupiter rejected it 23 times out of 23. The pool had stopped trading and its price froze.

Fix shipped: quiet pools are skipped.

@coingecko_api @superteam
```

## Thu 11 Dec · `day-8.png` (245 characters)

```
Day 8: same stock, two issuers, two prices.

xStocks and Ondo both tokenize the same shares. ATOMIQ compares them per share, after each token's on-chain multiplier.

MCDx traded 62 bps rich to MCDon on the live prices.

@coingecko_api @superteam
```

## Fri 12 Dec · `day-9.png` (225 characters)

```
ATOMIQ is submitted to the @coingecko_api x @superteam Long Tail hackathon.

Long-tail atomic arbitrage on Solana: find the gap, verify it, all or nothing.

Open source, with every result, good or bad:
github.com/Midas3007/ATOMIQ
```

## Sun 13 Dec · `day-10.png` (260 characters)

```
Day 10: ATOMIQ can now back-run.

When a big swap knocks a pool off its price, it trades it back in one Jito bundle.

A check inside the transaction makes it fail unless it made money. Tested on mainnet: short by 5 cents, it reverts.

@coingecko_api @superteam
```

## Any day · `day-11.png` (250 characters)

```
Building ATOMIQ in public, on the @coingecko_api.

CoinGecko finds the market: 43 tokens and 168 Solana pools, picked automatically. It also flags pools that stopped trading.

54 signals checked so far, 0 survived. Every result is posted.

@superteam
```
