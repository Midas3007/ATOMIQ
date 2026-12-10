// Contact sheet: stills at every beat, both aspects, for checking before a render.
// node docs/film/contact.js <dir>   then tile with docs/film/tile.py <dir>
const { chromium } = require('playwright');
const path = require('path');
const BEATS = process.env.BEATS ? process.env.BEATS.split(',').map(Number) : [2.5, 9, 14, 18.2, 20.3, 25, 30.5, 34, 39, 45, 48.5, 51, 54, 60, 64, 69.5, 71.6, 74.5, 78, 81.5, 85, 91.5, 94, 98, 104];
(async () => {
  const b = await chromium.launch();
  const shots = {};
  for (const aspect of (process.env.ASPECTS || 'wide,tall').split(',')) {
    const [w, h] = { wide: [1920, 1080], tall: [1080, 1920], feed: [1080, 1350] }[aspect];
    const p = await b.newPage({ viewport: { width: w, height: h } });
    p.on('pageerror', e => { console.error('page error:', e.message); process.exit(1); });
    await p.goto('file://' + (process.env.PAGE ? path.resolve(process.env.PAGE) : path.join(__dirname, 'film.html')) + '?aspect=' + aspect);
    await p.evaluate(() => window.ready);
    shots[aspect] = [];
    for (const t of BEATS) {
      await p.evaluate((t) => window.draw(t), t);
      shots[aspect].push(await p.screenshot({ type: 'png' }));
    }
    await p.close();
  }
  const fs = require('fs');
  const dir = process.argv[2] || 'contact';
  fs.mkdirSync(dir, { recursive: true });
  for (const a of (process.env.ASPECTS || 'wide,tall').split(',')) shots[a].forEach((buf, i) => fs.writeFileSync(path.join(dir, `${a}-${String(BEATS[i]).padStart(5, '0')}.png`), buf));
  await b.close();
})();
