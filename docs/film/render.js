// Renders film.html frame by frame (deterministic draw(t)) and pipes PNGs to ffmpeg.
// node docs/film/render.js <wide|tall> <out.mp4> [fromFrame] [toFrame]   (PAGE=other.html to render another page)
const { chromium } = require('playwright');
const { spawn } = require('child_process');
const path = require('path');
const [aspect = 'wide', out = `film-${aspect}.mp4`, from = '0', to] = process.argv.slice(2);
const FPS = 30;
(async () => {
  const [w, h] = { wide: [1920, 1080], tall: [1080, 1920], feed: [1080, 1350] }[aspect];
  const b = await chromium.launch();
  const p = await b.newPage({ viewport: { width: w, height: h } });
  p.on('pageerror', e => { console.error('page error:', e.message); process.exit(1); });
  await p.goto('file://' + (process.env.PAGE ? path.resolve(process.env.PAGE) : path.join(__dirname, 'film.html')) + '?aspect=' + aspect);
  await p.evaluate(() => window.ready);
  const dur = await p.evaluate(() => window.DUR);
  const f0 = Number(from), f1 = to ? Number(to) : Math.round(dur * FPS);
  const ff = spawn('ffmpeg', ['-y', '-loglevel', 'error', '-f', 'image2pipe', '-framerate', String(FPS), '-i', '-',
    '-c:v', 'libx264', '-preset', 'slow', '-crf', '15', '-pix_fmt', 'yuv420p', '-r', String(FPS), out], { stdio: ['pipe', 'inherit', 'inherit'] });
  const t0 = Date.now();
  for (let f = f0; f < f1; f++) {
    await p.evaluate((f) => window.draw(f / 30, f), f);
    const buf = await p.screenshot({ type: 'png' });
    if (!ff.stdin.write(buf)) await new Promise(r => ff.stdin.once('drain', r));
    if (f % 300 === 0) console.log(`${aspect} frame ${f}/${f1} ${((Date.now() - t0) / 1000).toFixed(0)}s`);
  }
  ff.stdin.end();
  await new Promise(r => ff.on('close', r));
  await b.close();
  console.log(`${aspect} done: ${f1 - f0} frames in ${((Date.now() - t0) / 1000).toFixed(0)}s -> ${out}`);
})();
