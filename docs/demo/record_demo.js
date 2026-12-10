// Records the ATOMIQ demo: drives the live dashboard with captions. Numbers in captions
// are read from the live /api/state and the captured `simulate` output, not hard-coded.
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

// Usage: from the repo root, with `longtail watch` running, save the output of
//   ./target/release/longtail simulate <MINT> --size 100 --symbol <SYM> 2>&1 \
//     | sed 's/\x1b\[[0-9;]*m//g' | grep -v INFO > docs/demo/sim_output.txt
// then: node docs/demo/record_demo.js   (writes docs/demo/video/*.webm; convert with ffmpeg)
const S = path.dirname(__filename);
const URL = 'http://127.0.0.1:8787/';
const W = 1920, H = 1080;
const simOut = fs.readFileSync(path.join(S, 'sim_output.txt'), 'utf8').trimEnd();
const sleep = (ms) => new Promise(r => setTimeout(r, ms));

function parseSim(t) {
  const m = t.match(/tx\s+(\d+) instructions, (\d+) bytes.*CU used Some\((\d+)\)/);
  const p = t.match(/quoted\s+profit \$(-?[\d.]+)/);
  return { ix: m[1], bytes: m[2], cu: Number(m[3]).toLocaleString('en-US'), profit: Number(p[1]) };
}

(async () => {
  const state = await (await fetch(URL + 'api/state')).json();
  const st = state.stats;
  const toks = state.tokens;
  const stocks = toks.filter(t => t.class === 'stock').length;
  const venues = toks.reduce((n, t) => n + t.venues.length, 0);
  const live = toks.reduce((n, t) => n + t.venues.filter(v => v.live).length, 0);
  // biggest cross-issuer premium where both measures agree (same sign, both >= 20 bps)
  const agree = state.cross_issuer
    .filter(r => r.per_share_gap_bps != null && r.cg_per_share_gap_bps != null
      && Math.sign(r.per_share_gap_bps) === Math.sign(r.cg_per_share_gap_bps)
      && Math.abs(r.per_share_gap_bps) >= 20 && Math.abs(r.cg_per_share_gap_bps) >= 20)
    .sort((a, b) => Math.min(Math.abs(b.per_share_gap_bps), Math.abs(b.cg_per_share_gap_bps))
                  - Math.min(Math.abs(a.per_share_gap_bps), Math.abs(a.cg_per_share_gap_bps)));
  const sim = parseSim(simOut);
  const x = agree[0];
  const xsym = x ? (x.symbol || x.token) : null;
  console.log({ stocks, venues, live, verified: st.verified_total, profitable: st.verified_profitable, sim, x: xsym });

  const browser = await chromium.launch();
  const ctx = await browser.newContext({
    viewport: { width: W, height: H }, deviceScaleFactor: 1,
    recordVideo: { dir: path.join(S, 'video'), size: { width: W, height: H } },
  });
  const page = await ctx.newPage();
  await page.goto(URL);
  await page.waitForFunction(() => document.querySelectorAll('#tokens tr').length > 10, null, { timeout: 60000 });
  await page.addStyleTag({ content: `
    #cap{position:fixed;left:50%;bottom:36px;transform:translateX(-50%);width:1500px;background:rgba(8,12,20,.92);
      color:#f3f6fb;font:500 30px/1.4 system-ui,-apple-system,Segoe UI,sans-serif;padding:22px 34px;border-radius:14px;
      border:1px solid rgba(120,200,255,.35);box-shadow:0 10px 40px rgba(0,0,0,.5);z-index:99999;transition:opacity .4s;text-align:center}
    #cap b{color:#7fd4ff}
    #card{position:fixed;inset:0;background:radial-gradient(circle at 30% 20%,#13233b,#070a10 70%);color:#eef3fa;z-index:99998;
      display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center;
      font-family:system-ui,-apple-system,Segoe UI,sans-serif;transition:opacity .6s;padding:0 160px}
    #card h1{font-size:120px;margin:0;letter-spacing:6px}
    #card .sub{font-size:44px;color:#9fd8ff;margin-top:18px}
    #card .small{font-size:28px;color:#8b98ab;margin-top:44px;line-height:1.6}
    #card .big{font-size:52px;line-height:1.45;font-weight:600}
    #term{position:fixed;left:50%;top:70px;transform:translateX(-50%);width:1680px;background:#05070b;color:#cfe3d0;
      font:22px/1.5 ui-monospace,Menlo,Consolas,monospace;padding:26px 30px;border-radius:12px;border:1px solid #2a3a4a;
      z-index:99997;white-space:pre;overflow:hidden;box-shadow:0 20px 60px rgba(0,0,0,.6);transition:opacity .5s}
    #term .p{color:#7fd4ff} #term .r{color:#ff7b7b;font-weight:700} #term .g{color:#ffd479}
    .hl{outline:4px solid #7fd4ff !important;outline-offset:6px;border-radius:10px;transition:outline .3s}
  `});

  const cap = (html) => page.evaluate((h) => {
    let c = document.getElementById('cap');
    if (!c) { c = document.createElement('div'); c.id = 'cap'; document.body.appendChild(c); }
    c.style.opacity = h ? 1 : 0; if (h) c.innerHTML = h;
  }, html);
  const card = (html) => page.evaluate((h) => {
    let c = document.getElementById('card');
    if (!c) { c = document.createElement('div'); c.id = 'card'; document.body.appendChild(c); }
    if (h) { c.innerHTML = h; c.style.opacity = 1; c.style.pointerEvents = 'auto'; }
    else { c.style.opacity = 0; c.style.pointerEvents = 'none'; }
  }, html);
  const focus = (sel, block = 'start') => page.evaluate(([s, b]) => {
    document.querySelectorAll('.hl').forEach(e => e.classList.remove('hl'));
    const el = s && document.querySelector(s);
    if (!el) { window.scrollTo({ top: 0, behavior: 'smooth' }); return; }
    const sec = el.closest('section') || el;
    sec.classList.add('hl');
    const y = sec.getBoundingClientRect().top + window.scrollY - 20;
    window.scrollTo({ top: b === 'start' ? y : y - 200, behavior: 'smooth' });
  }, [sel, block]);
  const scrollBy = (dy) => page.evaluate((d) => window.scrollBy({ top: d, behavior: 'smooth' }), dy);

  // 1. title
  await card(`<h1>ATOMIQ</h1><div class="sub">Long-tail atomic arbitrage on Solana</div>
    <div class="small">CoinGecko API × Superteam · Long Tail hackathon<br>Trading &amp; Financial Markets track</div>`);
  await sleep(7000);
  // 2. problem
  await card(`<div class="big">One tokenized stock trades in many small Solana pools,<br>and their prices drift apart.</div>
    <div class="small" style="font-size:38px;color:#9fd8ff">Is a gap real, and would it survive execution?<br>ATOMIQ answers that before any money moves.</div>`);
  await sleep(10000);
  // 3. dashboard overview
  await card(null); await focus(null);
  await cap(`A live dashboard on <b>real mainnet data</b>: nothing mocked, nothing signed or sent.`);
  await sleep(9000);
  // 4. universe
  await focus('#tokens');
  await cap(`<b>CoinGecko builds the universe:</b> ${stocks} tokenized stocks from its xStocks and pre-IPO categories,
    plus FX stablecoins and alts, and every pool for each from CoinGecko's on-chain API.`);
  await sleep(10000);
  await scrollBy(380);
  await cap(`${live} of ${venues} pools are priced live from Solana: Raydium, Orca, Meteora DLMM, AMM v4, read straight
    from chain. <b>◆</b> venues are priced from Jupiter quotes pinned to the pool. Swaps per hour come from CoinGecko.`);
  await sleep(11000);
  await cap(`Each token is checked on-chain for <b>risk flags</b>: transfer fees, transfer hooks,
    permanent delegates and xStocks' share multipliers.`);
  await sleep(8000);
  // 5. radar + funnel
  await focus('#funnel');
  await cap(`The spread engine compares every pair of pools in USDC, after pool fees, transfer fees and depth.
    The funnel shows how many routes it checked, and how close the best one came.`);
  await sleep(10000);
  await focus('#opps');
  await cap(st.above_threshold === 0
    ? `Since this run started, <b>no route has beaten the bar</b>: these pools are priced within their fees of each other.
       That honest answer is the point.`
    : `${st.above_threshold} route checks beat the bar this run, and each goes on to verification.`);
  await sleep(9000);
  // 6. jupiter
  await focus('#verifs');
  await cap(`A signal is only a candidate. <b>Jupiter</b> re-quotes it at real sizes.
    So far: ${st.verified_profitable} of ${st.verified_total} signals survived.`);
  await sleep(9000);
  await cap(`Each rejection fixed a pricing bug: one-sided Meteora bins, and a <b>1% Token-2022 transfer fee</b>
    that turned ANTHRP's +180 bps "edge" into −2.1%. Both costs are now read from chain.`);
  await sleep(11000);
  // 7. simulation
  await focus('#sims', 'center');
  await cap(`Survivors become <b>one atomic transaction</b>: Kamino flash loan → swap → swap → repay → Jito tip.`);
  await sleep(7000);
  const lines = simOut.split('\n').map(l => l.replace(/&/g, '&amp;').replace(/</g, '&lt;'))
    .map(l => /RESULT|insufficient/.test(l) ? `<span class="r">${l}</span>`
      : /^\s*(tx|quoted)/.test(l) ? `<span class="g">${l}</span>` : l);
  await page.evaluate((h) => {
    const t = document.createElement('div'); t.id = 'term'; t.innerHTML = h; document.body.appendChild(t);
  }, `<span class="p">$ longtail simulate USDG --size 100</span>\n` + lines.join('\n'));
  await cap(`Simulated on mainnet: ${sim.ix} instructions, ${sim.bytes} bytes, ${sim.cu} compute units.
    The round trip came back <b>$${Math.abs(sim.profit).toFixed(3)} short</b>…`);
  await sleep(9000);
  await cap(`…so the flash-loan repay failed with "insufficient funds", and <b>the whole transaction reverted</b>.
    A losing trade costs nothing but the attempt.`);
  await sleep(10000);
  await page.evaluate(() => document.getElementById('term').remove());
  // 8. cross-issuer
  await focus('#xiss');
  await cap(x
    ? `Bonus: <b>the same stock from two issuers</b>. xStocks vs Ondo, per share, after each token's on-chain multiplier.
       Biggest premium on both measures right now: <b>${xsym}</b>, ${Math.round(x.per_share_gap_bps)} bps live, ${Math.round(x.cg_per_share_gap_bps)} bps on CoinGecko.`
    : `Bonus: <b>the same stock from two issuers</b>. xStocks vs Ondo, per share, after each token's on-chain multiplier.`);
  await sleep(14000);
  // 9. close
  await cap(null);
  await card(`<h1 style="font-size:96px">ATOMIQ</h1>
    <div class="sub">Open source · API keys optional: judges can run it in one command · live trading switched off for now: every trade is tested before it’s sent</div>
    <div class="small" style="font-size:36px;color:#dfe8f3">github.com/Midas3007/ATOMIQ</div>
    <div class="small">Price data by CoinGecko · On-chain data provided by GeckoTerminal</div>`);
  await sleep(9000);

  const vid = page.video();
  await ctx.close();
  await browser.close();
  console.log('video:', await vid.path());
})().catch(e => { console.error(e); process.exit(1); });
