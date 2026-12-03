# ATOMIQ film

A 108-second explainer in two cuts, made entirely in code: no stock footage, no AI images, no paid tools.

- **Picture:** `film.html` is one canvas page with a deterministic `draw(t)`. It uses no wall clock and only
  seeded randomness, and lays out the 16:9 and 9:16 cuts separately (`?aspect=wide|tall`).
- **Score:** `score.py` (numpy/scipy) synthesises an original modern-classical score in D major: felt piano,
  cello, strings, harp and celesta. Every cue is timed to the picture.
- **Render:** `render.js` drives Chromium frame by frame and pipes PNGs to ffmpeg. The audio is muxed in and
  normalised to −16 LUFS / −1.5 dBTP.
- **Checks:** `contact.js` plus `tile.py` make a contact sheet of stills at every beat, in both aspects.
- **Logo:** `logo.js` exports the mark, wordmark and a 4 s seamless loop to `docs/brand/`, from the same
  geometry the film uses.

## The idea

ATOMIQ's trade is atomic: it either completes, or it never happened. The film is told as an atom forming:

1. **Darkness.** A single point of gold light.
2. **The problem.** The point splits into six glass pools at different levels: NVDAx's six Solana venues.
3. **CoinGecko.** A scan line finds them, and they shrink into a field of 168 pools.
4. **Read the chain.** The camera dives into one pool and finds its liquidity, drawn bar by bar.
5. **The gap.** Back out to two pools at two levels. A cost layer settles over the cheap pool's level and
   rises past the rich one: the gap is gone.
6. **Proof.** Thirty signals stream through Jupiter's gate. All thirty turn red.
7. **All or nothing.** The gate bends into a ring: borrow, swap, swap, repay. The electron comes back
   short, so everything rewinds.
8. **The logo.** The ring tilts into an orbit and gains two more, forming the atom, which is the O of ATOMIQ.
   Closing line: "If it can't win, it never happened."

## Palette and type

- **Background:** deep navy `#060a14`.
- **Gold:** hero `#D4AF37`, highlight `#F3D77A`. Used for ATOMIQ itself: the glass, the light, the atom.
- **Solana gradient:** `#9945FF` to `#14F195`, used only for on-chain liquidity.
- **Soft red `#ff7a7a`:** losses only.
- **Text:** `#F4F4F0`, captions `#8C8C88`.
- **Type:** Inter Display, Inter and JetBrains Mono.

## Where the numbers come from (live runs, 3 Dec 2026)

| On screen | Source |
|---|---|
| Six NVDAx venues: Byreal, Orca ×2, Raydium ×2, Meteora | CoinGecko on-chain API, via the dashboard's universe |
| 43 tokens · 31 tokenized stocks · 168 pools | dashboard `/api/state` |
| USDG: gap +1.6 bps, costs 2.8 bps, net −1.2 bps | dashboard "closest call", 21:35 UTC |
| 30 signals checked, 0 survived | `verified.jsonl` (all 30 rejected by Jupiter) |
| 8 instructions, 898 bytes, $0.027 short, reverted | `longtail simulate` (USDG, 100 USDC), `simulated.jsonl`, 22:04 UTC |

Pool levels and liquidity bars are illustrations, and the gap scene's vertical scale is exaggerated.
Every number shown is from the runs listed above.

## Re-render

```bash
python3 docs/film/score.py score.wav
node docs/film/render.js wide film-wide.mp4
node docs/film/render.js tall film-tall.mp4
ffmpeg -i film-wide.mp4 -i score.wav -map 0:v -map 1:a -c:v copy -c:a aac -b:a 192k \
  -af loudnorm=I=-16:TP=-1.5:LRA=11 -shortest atomiq-film-16x9.mp4
```

To render in parallel, pass a frame range: `render.js wide part1.mp4 0 1620`. Then join the parts with
ffmpeg's concat demuxer.
