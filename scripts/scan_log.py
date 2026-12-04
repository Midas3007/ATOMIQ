"""Long-run scan recorder: samples the running dashboard once a minute and logs, per asset class,
the closest route to the bar (net bps minus that class's threshold), plus any route that beats it.

    python3 scripts/scan_log.py out.jsonl [interval_secs]      # needs `longtail watch` running
    python3 scripts/scan_log.py --summary out.jsonl            # per-class report of a finished run
"""
import json
import sys
import time
import urllib.request
from collections import defaultdict

URL = 'http://127.0.0.1:8787/api/state'


def sample():
    d = json.load(urllib.request.urlopen(URL, timeout=10))
    best = {}
    beats = []
    for o in d.get('opportunities', []):
        if o.get('source') != 'live':
            continue
        margin = o['net_bps'] - o['min_net_bps']
        row = {'token': o['token'], 'net_bps': round(o['net_bps'], 2), 'gross_bps': round(o['gross_bps'], 2),
               'margin_bps': round(margin, 2), 'buy': f"{o['buy']['dex']}/{o['buy']['quote']}",
               'sell': f"{o['sell']['dex']}/{o['sell']['quote']}", 'suspect': o.get('suspect', False)}
        c = o['class']
        if c not in best or margin > best[c]['margin_bps']:
            best[c] = row
        if margin >= 0:
            beats.append({**row, 'class': c, 'actionable': o.get('actionable')})
    st = d['stats']
    return {'ts': d.get('now'), 'live_pools': st['live_pools'], 'pools': st['pools'],
            'route_checks': st['route_checks'], 'signals_total': st['signals_total'],
            'verified_total': st['verified_total'], 'verified_profitable': st['verified_profitable'],
            'us_market_open': d.get('us_market_open'), 'best': best, 'beats': beats}


def record(path, every):
    with open(path, 'a') as f:
        while True:
            try:
                s = sample()
                f.write(json.dumps(s) + '\n')
                f.flush()
                for b in s['beats']:
                    print(f"BEAT {s['ts']} {b['class']} {b['token']} net {b['net_bps']} bps "
                          f"(margin +{b['margin_bps']}) {b['buy']} -> {b['sell']}", flush=True)
            except Exception as e:                       # scanner restarting: keep going
                print(f"skip: {e}", file=sys.stderr, flush=True)
            time.sleep(every)


def summary(path):
    rows = [json.loads(l) for l in open(path) if l.strip()]
    if not rows:
        print('no samples')
        return
    print(f"{len(rows)} samples, {rows[0]['ts'][:16]} to {rows[-1]['ts'][:16]} UTC")
    last = rows[-1]
    print(f"signals {last['signals_total']}, Jupiter-verified {last['verified_total']} "
          f"(profitable {last['verified_profitable']}), route checks this run {last['route_checks']:,}")
    per = defaultdict(list)
    for r in rows:
        for c, b in r['best'].items():
            per[c].append((b['margin_bps'], b, r['ts']))
    for c in sorted(per):
        ms = sorted(m for m, _, _ in per[c])
        top_m, top_b, top_ts = max(per[c], key=lambda x: x[0])
        within5 = sum(1 for m in ms if m >= -5)
        print(f"\n{c}: {len(ms)} samples, closest {top_m:+.1f} bps from the bar "
              f"({top_b['token']} {top_b['buy']} -> {top_b['sell']}, net {top_b['net_bps']:+.1f}, {top_ts[11:16]} UTC)")
        print(f"   median closest {ms[len(ms) // 2]:+.1f} bps · within 5 bps of the bar in {within5} of {len(ms)} samples")
        toks = defaultdict(int)
        for _, b, _ in per[c]:
            toks[b['token']] += 1
        print('   most often closest: ' + ', '.join(f"{t} ({n})" for t, n in sorted(toks.items(), key=lambda x: -x[1])[:5]))
    beats = [b | {'ts': r['ts']} for r in rows for b in r['beats']]
    print(f"\nroutes that beat the bar: {len(beats)} sample-hits")
    for b in beats[:20]:
        print(f"   {b['ts'][11:16]} {b['class']} {b['token']} net {b['net_bps']:+.1f} (margin {b['margin_bps']:+.1f}) "
              f"{b['buy']} -> {b['sell']}{' SUSPECT' if b['suspect'] else ''}")


if __name__ == '__main__':
    if sys.argv[1] == '--summary':
        summary(sys.argv[2])
    else:
        record(sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 60)
