// Renders the daily post images: node docs/social/render.js  ->  docs/social/day-1.png ... day-9.png
const { chromium } = require('playwright');
const path = require('path');
(async () => {
  const b = await chromium.launch();
  const p = await b.newPage({ viewport: { width: 1080, height: 1350 } });
  p.on('pageerror', e => { console.error('page error:', e.message); process.exit(1); });
  await p.goto('file://' + path.join(__dirname, 'cards.html'));
  await p.evaluate(() => window.ready);
  const n = await p.evaluate(() => window.N);
  for (let i = 1; i <= n; i++) {
    await p.evaluate((i) => window.draw(i), i);
    await p.locator('canvas').screenshot({ path: path.join(__dirname, `day-${i}.png`) });
  }
  await b.close();
  console.log(`${n} cards`);
})();
