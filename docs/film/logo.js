// Exports the logo from film.html's own geometry: mark + wordmark PNGs and a 4 s seamless spin loop.
// node docs/film/logo.js <outdir>
const { chromium } = require('playwright');
const path = require('path');
const fs = require('fs');
const out = process.argv[2] || 'docs/brand';
const url = (q) => 'file://' + path.join(__dirname, 'film.html') + '?' + q;
(async () => {
  const b = await chromium.launch();
  async function shot(q, w, h, file, fn, bg) {
    const p = await b.newPage({ viewport: { width: w, height: h } });
    await p.goto(url(q)); await p.evaluate(() => window.ready);
    if (bg) await p.evaluate(() => { document.body.style.background = '#060a14'; });
    await p.evaluate(fn);
    if (bg) await p.evaluate(() => { const c = document.getElementById('c'); const x = c.getContext('2d'); x.globalCompositeOperation = 'destination-over'; x.setTransform(1,0,0,1,0,0); x.fillStyle = '#060a14'; x.fillRect(0, 0, c.width, c.height); });
    await p.locator('#c').screenshot({ path: path.join(out, file), omitBackground: !bg });
    await p.close();
  }
  await shot('size=1024x1024', 1024, 1024, 'atomiq-mark.png', () => window.drawLogo('mark', 0.35));
  await shot('size=1024x1024', 1024, 1024, 'atomiq-mark-navy.png', () => window.drawLogo('mark', 0.35), true);
  await shot('size=2400x720', 2400, 720, 'atomiq-wordmark.png', () => window.drawLogo('wordmark', 0.35));
  await shot('size=2400x720', 2400, 720, 'atomiq-wordmark-navy.png', () => window.drawLogo('wordmark', 0.35), true);
  // 4 s loop: one full orbit, 30 fps, frame 120 == frame 0
  const dir = path.join(out, '.loop'); fs.mkdirSync(dir, { recursive: true });
  const p = await b.newPage({ viewport: { width: 1200, height: 360 } });
  await p.goto(url('size=1200x360')); await p.evaluate(() => window.ready);
  for (let f = 0; f < 120; f++) {
    await p.evaluate((f) => { window.drawLogo('wordmark', 0.35 + f / 120 * Math.PI * 2);
      const c = document.getElementById('c'), x = c.getContext('2d'); x.globalCompositeOperation = 'destination-over'; x.setTransform(1,0,0,1,0,0); x.fillStyle = '#060a14'; x.fillRect(0, 0, c.width, c.height); x.globalCompositeOperation = 'source-over'; }, f);
    await p.locator('#c').screenshot({ path: path.join(dir, `f${String(f).padStart(3, '0')}.png`) });
  }
  await b.close();
})();
