"""Original score for the ATOMIQ product demo: mellow lo-fi in D (Rhodes, upright bass,
brushes, soft kick, vibraphone), 84 BPM with swing, timed to demo.html's timeline.
Pure numpy/scipy synthesis.

    python3 docs/demo-film/score.py out.wav
"""
import sys
import numpy as np
from scipy.signal import fftconvolve, butter, sosfilt

SR = 48000
DUR = 112.0
N = int(SR * DUR)
L = np.zeros(N)
R = np.zeros(N)
rs = np.random.default_rng(84)

NAMES = {'C': -9, 'C#': -8, 'D': -7, 'D#': -6, 'E': -5, 'F': -4, 'F#': -3, 'G': -2, 'G#': -1, 'A': 0, 'A#': 1, 'B': 2}


def hz(n):
    return 440.0 * 2 ** ((NAMES[n[:-1]] + (int(n[-1]) - 4) * 12) / 12)


def tt(d):
    return np.arange(int(d * SR)) / SR


def place(sig, t0, pan=0.0, gain=1.0):
    i = int(t0 * SR)
    if i >= N or t0 < 0:
        return
    sig = sig[: N - i] * gain
    a = (pan + 1) * np.pi / 4
    L[i:i + len(sig)] += sig * np.cos(a)
    R[i:i + len(sig)] += sig * np.sin(a)


def release(sig, r=0.08):
    n = min(len(sig), int(r * SR))
    sig[-n:] *= np.linspace(1, 0, n) ** 2
    return sig


def lp(sig, f, order=2):
    return sosfilt(butter(order, f, 'low', fs=SR, output='sos'), sig)


# ---------- instruments: soft attacks everywhere ----------
def rhodes(n, vel=0.3, d=3.0):
    """FM electric piano: 1:1 body whose brightness decays, faint tine at 14x, slow tremolo."""
    f, t = hz(n), tt(d)
    idx = 1.4 * np.exp(-t * 2.2) + 0.25
    body = np.sin(2 * np.pi * f * t + idx * np.sin(2 * np.pi * f * t))
    tine = 0.06 * np.exp(-t * 9) * np.sin(2 * np.pi * f * 14 * t)
    s = (body + tine) * np.exp(-t * 0.9) * (1 - np.exp(-t / 0.006))
    s *= 1 + 0.12 * np.sin(2 * np.pi * 4.6 * t)
    return release(lp(s * vel, 3800), 0.25)


def vibe(n, vel=0.22, d=3.5):
    f, t = hz(n), tt(d)
    s = np.sin(2 * np.pi * f * t) + 0.25 * np.exp(-t * 3) * np.sin(2 * np.pi * 4 * f * t) \
        + 0.08 * np.exp(-t * 8) * np.sin(2 * np.pi * 10 * f * t)
    s *= np.exp(-t * 0.8) * (1 - np.exp(-t / 0.004)) * (1 + 0.22 * np.sin(2 * np.pi * 5.5 * t))
    return release(s * vel, 0.3)


def bass(n, vel=0.32, d=0.9):
    f, t = hz(n), tt(d)
    s = np.sin(2 * np.pi * f * t) + 0.35 * np.sin(2 * np.pi * 2 * f * t) * np.exp(-t * 5) \
        + 0.12 * np.sin(2 * np.pi * 3 * f * t) * np.exp(-t * 8)
    s *= np.exp(-t * 2.6) * (1 - np.exp(-t / 0.014))
    return release(s * vel, 0.12)


def kick(vel=0.5):
    t = tt(0.4)
    f = 48 + 42 * np.exp(-t * 28)
    s = np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-t * 9) * (1 - np.exp(-t / 0.003))
    return release(s * vel, 0.05)


def brush(vel=0.12, d=0.3):
    t = tt(d)
    s = rs.standard_normal(len(t))
    s = sosfilt(butter(2, [1400, 6000], 'band', fs=SR, output='sos'), s)
    s *= np.exp(-t * 12) * (1 - np.exp(-t / 0.012))
    return release(s * vel, 0.05)


def shaker(vel=0.04):
    t = tt(0.12)
    s = sosfilt(butter(2, 6500, 'high', fs=SR, output='sos'), rs.standard_normal(len(t)))
    s *= np.exp(-t * 40) * (1 - np.exp(-t / 0.006))
    return s * vel


def pad(notes, t0, d, vel=0.035):
    for i, n in enumerate(notes):
        f, t = hz(n), tt(d)
        s = sum(np.sin(2 * np.pi * f * (1 + det) * t + det * 900) for det in (-0.003, 0, 0.003))
        s = lp(s, 1800) * np.minimum(1, t / 1.2) * np.minimum(1, (d - t) / 1.5)
        place(s * vel, t0, pan=(i / max(1, len(notes) - 1) - 0.5) * 1.2)


# ---------- harmony ----------
BPM = 84
BEAT = 60 / BPM
BAR = 4 * BEAT
SW = 2 / 3                                  # swing: offbeat eighths land at 2/3 of the beat
CH = {
    'Gmaj9': ('G2', ['B3', 'D4', 'F#4', 'A4']),
    'F#m7':  ('F#2', ['A3', 'C#4', 'E4', 'G#4']),
    'Em9':   ('E2', ['G3', 'B3', 'D4', 'F#4']),
    'A13':   ('A1', ['G3', 'C#4', 'F#4', 'B4']),
    'Bm9':   ('B1', ['D4', 'F#4', 'A4', 'C#5']),
    'Dmaj9': ('D2', ['F#3', 'A3', 'C#4', 'E4']),
}
PROG = ['Gmaj9', 'F#m7', 'Em9', 'A13']
G0 = 12.0                                   # the groove starts as the dashboard finishes opening
BREAK = (79.0, 88.0)                        # the revert: drums out, minor colour
STOP = 97.6                                 # groove stops for the pull-back and the lift
FINAL = 100.6                               # final chord under the closing line


def chord_at(t):
    if BREAK[0] <= t < BREAK[1]:
        return 'Bm9' if (t - BREAK[0]) < 4.5 else 'Em9'
    k = int(np.floor((t - G0) / BAR)) % 4 if t >= G0 else int(t / BAR) % 4
    return PROG[k]


# intro: the atom forms. Pads, one vibraphone note per orbit, a Rhodes chord for the wordmark
pad(['D3', 'A3', 'E4'], 0.6, 8.4, 0.03)
for t0, n in [(2.0, 'A4'), (2.5, 'C#5'), (3.0, 'E5')]:
    place(vibe(n, 0.18), t0, pan={'A4': -0.4, 'C#5': 0.0, 'E5': 0.4}[n])
place(vibe('D4', 0.12, 4), 1.8, 0)                                  # the nucleus
for i, n in enumerate(CH['Gmaj9'][1]):
    place(rhodes(n, 0.16, 4.5), 3.6 + i * 0.05, pan=-0.3 + i * 0.2)
place(bass('G2', 0.22, 3), 3.6)
for i, n in enumerate(CH['F#m7'][1]):
    place(rhodes(n, 0.14, 4), 3.6 + BAR + i * 0.05, pan=-0.3 + i * 0.2)
place(bass('F#2', 0.2, 3), 3.6 + BAR)
# the atom folds to its nucleus, the dashboard grows out of it: a soft rising swell
pad(['E3', 'B3', 'F#4', 'A4'], 8.4, 4.4, 0.03)
place(vibe('A5', 0.12, 4), 9.4, 0.3)

# groove
bar = 0
t = G0
while t < STOP - 0.01:
    name = chord_at(t + 0.01)
    root, voic = CH[name]
    brk = BREAK[0] <= t < BREAK[1]
    beats = [t + b * BEAT for b in range(4)]
    off = [t + (b + SW) * BEAT for b in range(4)]
    # Rhodes comp: beat 1 and the swung "and" of 2, softer pickup on the "and" of 4 every other bar
    hits = [(beats[0], 0.2), (off[1], 0.13)] + ([(off[3], 0.08)] if bar % 2 else [])
    if brk:
        hits = [(beats[0], 0.18)]
    for th, v in hits:
        for i, n in enumerate(voic):
            place(rhodes(n, v, 2.6 if not brk else 4.5), th + i * 0.012, pan=-0.35 + i * 0.23)
    # bass
    if not brk:
        place(bass(root, 0.34), beats[0])
        fifth = {'G2': 'D3', 'F#2': 'C#3', 'E2': 'B2', 'A1': 'E2'}[root]
        place(bass(fifth, 0.24, 0.6), beats[2])
        walk = {'Gmaj9': 'G#2', 'F#m7': 'F2', 'Em9': 'G#2', 'A13': 'C#2'}[name]
        place(bass(walk, 0.18, 0.4), off[3])
        # drums
        for b in range(4):
            place(shaker(0.035 + 0.01 * (b % 2)), beats[b] + rs.normal(0, 0.004), pan=0.35)
            place(shaker(0.025), off[b] + rs.normal(0, 0.004), pan=0.35)
        place(kick(0.5), beats[0])
        place(kick(0.32), off[1])
        place(brush(0.13), beats[1] + 0.01, pan=-0.15)
        place(brush(0.13), beats[3] + 0.01, pan=-0.15)
    else:
        place(bass(root, 0.26, 3.2), beats[0])
    bar += 1
    t += BAR

# one vibraphone note per highlighted element, from the chord under it
NOTE_UP = {'Gmaj9': ['B4', 'D5', 'F#5', 'A5'], 'F#m7': ['A4', 'C#5', 'E5'], 'Em9': ['G4', 'B4', 'D5', 'F#5'],
           'A13': ['C#5', 'E5', 'F#5'], 'Bm9': ['D5', 'F#5', 'C#5'], 'Dmaj9': ['F#5', 'A5', 'E5']}
CUES = [12.9, 21.9, 31.9, 41.4, 49.9, 58.4, 64.9, 73.9, 88.9]
for i, c in enumerate(CUES):
    ns = NOTE_UP[chord_at(c)]
    place(vibe(ns[i % len(ns)], 0.17), c, pan=0.25 if i % 2 else -0.25)
    place(vibe(ns[(i + 1) % len(ns)], 0.11), c + BEAT * SW, pan=-0.25 if i % 2 else 0.25)

# the revert: the terminal card opens, the RESULT line lands on a low, soft minor colour
pad(['B2', 'F#3', 'D4'], 79.2, 8.6, 0.035)
place(vibe('F#4', 0.15, 4), 82.2, -0.2)
place(vibe('D4', 0.12, 4), 82.8, 0.2)

# pull back and the lift into the closing line
pad(['E3', 'B3', 'D4', 'A4'], 97.4, 3.6, 0.035)
for i, n in enumerate(['A4', 'B4', 'D5', 'E5', 'F#5', 'A5']):
    place(vibe(n, 0.1 + 0.015 * i, 3), 98.2 + i * 0.36, pan=-0.5 + i * 0.2)
# final chord under "Every gap is checked before a cent moves." and the end card
root, voic = CH['Dmaj9']
place(bass(root, 0.3, 9), FINAL)
for i, n in enumerate(voic + ['A4']):
    place(rhodes(n, 0.17, 10), FINAL + i * 0.05, pan=-0.4 + i * 0.2)
pad(['D3', 'A3', 'C#4', 'E4', 'F#4'], FINAL, 10.5, 0.03)
place(vibe('F#5', 0.12, 7), 104.8, 0.3)
place(vibe('E5', 0.09, 7), 105.3, -0.3)

# tape hiss bed: the lo-fi air
hiss = lp(rs.standard_normal(N), 5000) * 0.0025
L += hiss
R += np.roll(hiss, 997)


# ---------- mix ----------
def ir(seed, rt60=1.9, d=2.6):
    t = tt(d)
    g = np.random.default_rng(seed).standard_normal(len(t)) * np.exp(-6.9 * t / rt60)
    g = lp(g, 4800)
    g[: int(0.02 * SR)] *= np.linspace(0, 1, int(0.02 * SR))
    return g / np.sqrt(np.sum(g ** 2))


ia, ib, ic = ir(5), ir(6), ir(7)
irL, irR = 0.75 * ia + 0.66 * ic, 0.75 * ib + 0.66 * ic
dry = np.stack([L, R])
wet = np.stack([fftconvolve(L, irL)[:N], fftconvolve(R, irR)[:N]])
mix = dry * 0.9 + wet * 0.32
lo = sosfilt(butter(4, 140, 'low', fs=SR, output='sos'), mix, axis=1)
mix = mix - lo + lo.mean(axis=0, keepdims=True)                     # bass centred
mix = sosfilt(butter(2, 30, 'high', fs=SR, output='sos'), mix, axis=1)
mix = sosfilt(butter(2, 10000, 'low', fs=SR, output='sos'), mix, axis=1)   # warm, lo-fi top
fade = np.ones(N)
fi, fo = int(1.0 * SR), int(2.5 * SR)
fade[:fi] = np.linspace(0, 1, fi)
fade[-fo:] = np.linspace(1, 0, fo) ** 2
mix *= fade
mix /= np.max(np.abs(mix)) / 0.7

from scipy.io import wavfile
out = sys.argv[1] if len(sys.argv) > 1 else 'score.wav'
wavfile.write(out, SR, (mix.T * 32767).astype(np.int16))
print('wrote', out, f'{DUR:.0f}s')
