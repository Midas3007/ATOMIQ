// Captures the live dashboard for the demo film: a full-page screenshot at 2x, the position of
// every panel (CSS px), and facts.json with the live numbers the captions use.
// node docs/demo-film/capture.js <outdir> <sim_output.txt>
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');
const [out = 'docs/demo-film/capture', simFile] = process.argv.slice(2);
(async () => {
  fs.mkdirSync(out, { recursive: true });
  const st = await (await fetch('http://127.0.0.1:8787/api/state')).json();
  const b = await chromium.launch();
  const p = await b.newPage({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: 2 });
  await p.goto('http://127.0.0.1:8787/');
  await p.waitForFunction(() => document.querySelectorAll('#tokens tr').length > 20 && document.querySelectorAll('#verifs tr').length > 3);
  await p.waitForTimeout(2500);
  // freeze the page so the screenshot and the boxes describe the same moment
  await p.evaluate(() => { window.setInterval = () => 0; window.setTimeout = () => 0; });
  const boxes = await p.evaluate(() => {
    const r = (el) => { if (!el) return null; const b = el.getBoundingClientRect(); return { x: b.left + scrollX, y: b.top + scrollY, w: b.width, h: b.height }; };
    const sec = (id) => r(document.getElementById(id)?.closest('section'));
    const tok = document.getElementById('tokens');
    const rows = [...tok.querySelectorAll('tr')];
    const head = rows[0].children; const col = (i) => r(head[i]);
    const diamond = [...tok.querySelectorAll('.chip')].find(c => c.textContent.includes('◆'));
    const flagged = [...tok.querySelectorAll('td')].find(td => /fee|delegate|hook|×/.test(td.textContent) && td.textContent.length < 60);
    const simRow = document.querySelector('#sims tr:nth-child(2)');
    return {
      page: { w: document.documentElement.scrollWidth, h: document.documentElement.scrollHeight },
      header: r(document.querySelector('header') || document.querySelector('h1')),
      kpis: r(document.getElementById('kpis')), funnel: sec('funnel'), closest: r(document.getElementById('closest')),
      opps: sec('opps'), verifs: sec('verifs'), sims: sec('sims'), xiss: sec('xiss'), tokens: sec('tokens'),
      tokRows: rows.slice(0, 9).map(r), tokHead: [...head].map(r),
      diamond: r(diamond), flagged: r(flagged), simRow: r(simRow),
      xiRow: r(document.querySelector('#xiss tr:nth-child(2)')), verRow: r(document.querySelector('#verifs tr:nth-child(2)')), oppRow: r(document.querySelector('#opps tr:nth-child(2)')),
      how: r([...document.querySelectorAll('h2')].find(h => /How a trade/.test(h.textContent))?.closest('section')),
    };
  });
  await p.screenshot({ path: path.join(out, 'dashboard.png'), fullPage: true });
  await b.close();
  const toks = st.tokens, venues = toks.flatMap(t => t.venues);
  const agree = (st.cross_issuer || []).filter(r => r.per_share_gap_bps != null && r.cg_per_share_gap_bps != null
      && Math.sign(r.per_share_gap_bps) === Math.sign(r.cg_per_share_gap_bps)
      && Math.abs(r.per_share_gap_bps) >= 20 && Math.abs(r.cg_per_share_gap_bps) >= 20)
    .sort((a, b) => Math.min(Math.abs(b.per_share_gap_bps), Math.abs(b.cg_per_share_gap_bps)) - Math.min(Math.abs(a.per_share_gap_bps), Math.abs(a.cg_per_share_gap_bps)));
  const sim = simFile ? fs.readFileSync(simFile, 'utf8').trimEnd() : '';
  const m = sim.match(/tx\s+(\d+) instructions, (\d+) bytes.*CU used Some\((\d+)\)/), q = sim.match(/quoted\s+profit \$(-?[\d.]+)/);
  const facts = {
    when: st.now, tokens: toks.length, stocks: toks.filter(t => t.class === 'stock').length, pools: venues.length,
    live: venues.filter(v => v.live).length, quoted: venues.filter(v => v.priced_by === 'jupiter-quote').length,
    evaluations: st.stats.evaluations, route_checks: st.stats.route_checks, above: st.stats.above_threshold,
    verified: st.stats.verified_total, profitable: st.stats.verified_profitable,
    xi: agree[0] ? { sym: agree[0].symbol || agree[0].token, twin: agree[0].twin_symbol, live: Math.round(agree[0].per_share_gap_bps), cg: Math.round(agree[0].cg_per_share_gap_bps) } : null,
    sim: m ? { ix: +m[1], bytes: +m[2], cu: +m[3], profit: +q[1], text: sim } : null,
  };
  fs.writeFileSync(path.join(out, 'boxes.json'), JSON.stringify(boxes, null, 1));
  fs.writeFileSync(path.join(out, 'facts.json'), JSON.stringify(facts, null, 1));
  fs.writeFileSync(path.join(out, 'data.js'), `window.BOXES = ${JSON.stringify(boxes)};\nwindow.FACTS = ${JSON.stringify(facts)};\n`);
  console.log(JSON.stringify({ page: boxes.page, ...facts, sim: facts.sim && { ...facts.sim, text: undefined } }));
})();
