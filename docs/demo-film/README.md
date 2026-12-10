# ATOMIQ product demo

A 112-second walkthrough of the live dashboard in three cuts (16:9, 9:16 and 4:5), made in code in the same style as
the [film](../film): one continuous camera, no cuts, and an original score.

- **Capture:** `capture.js` screenshots the running dashboard (`longtail watch`) and saves `capture/`: the
  screenshot, where each panel sits on the page (`boxes.json`), and the live numbers the captions use
  (`facts.json`, read from `/api/state` and a saved `longtail simulate` output). Capture taken 3 Dec 2026, 23:34 UTC.
- **Picture:** `demo.html` is a canvas page with a deterministic `draw(t)`. A point of light becomes the atom,
  the dashboard grows out of its nucleus, and the camera glides from panel to panel. Each panel is lit with a
  gold outline while the rest of the page dims. The real simulate output unfolds as a terminal card, then the
  page folds back into the atom.
- **4:5 feed cut** (`?aspect=feed`, 1080×1350): adds a header band with one large number per scene that counts
  up (pools live, tokens found, route checks, 31 → 0, −$0.027), a chapter rail with one dot per scene, and soft
  feathered sides so wide panels fade out instead of being cut off.
- **Score:** `score.py` synthesises mellow lo-fi in D at 84 BPM with swing: Rhodes, upright bass, brushes, a soft
  kick and vibraphone. Drums come in as the dashboard opens and drop out at the revert. One vibraphone note
  marks each panel, and a lift leads into the closing line and a final Dmaj9 chord.
- **Render:** `PAGE=docs/demo-film/demo.html node docs/film/render.js <wide|tall|feed> out.mp4`, then
  `docs/film/finish.sh` muxes the score at −16 LUFS / −1.5 dBTP. The steps are in [../DEMO_SCRIPT.md](../DEMO_SCRIPT.md).

Every number on screen comes from the capture. Nothing is typed in by hand.
