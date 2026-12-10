"""Original score for the ATOMIQ film: modern classical (felt piano, cello, strings,
harp, celesta), D major, timed to film.html's timeline. Pure numpy/scipy synthesis.

    python3 docs/film/score.py out.wav
"""
import sys
import numpy as np
from scipy.signal import fftconvolve, butter, sosfilt

SR = 48000
DUR = 108.0
N = int(SR * DUR)
L = np.zeros(N)
R = np.zeros(N)
rs = np.random.default_rng(2026)

NAMES = {'C': -9, 'C#': -8, 'Db': -8, 'D': -7, 'D#': -6, 'Eb': -6, 'E': -5, 'F': -4, 'F#': -3, 'Gb': -3,
         'G': -2, 'G#': -1, 'Ab': -1, 'A': 0, 'A#': 1, 'Bb': 1, 'B': 2}


def hz(n):
    name, octv = n[:-1], int(n[-1])
    return 440.0 * 2 ** ((NAMES[name] + (octv - 4) * 12) / 12)


def place(sig, t0, pan=0.0, gain=1.0):
    """Mix a mono signal in at t0 seconds, equal-power pan -1..1."""
    i = int(t0 * SR)
    if i >= N:
        return
    sig = sig[: N - i] * gain
    a = (pan + 1) * np.pi / 4
    L[i:i + len(sig)] += sig * np.cos(a)
    R[i:i + len(sig)] += sig * np.sin(a)


def tt(d):
    return np.arange(int(d * SR)) / SR


def release(sig, r=0.08):
    n = min(len(sig), int(r * SR))
    sig[-n:] *= np.linspace(1, 0, n) ** 2
    return sig


# ---------- instruments (soft attacks everywhere) ----------
def piano(n, vel=0.5, d=5.0):
    """Felt piano: slightly inharmonic partials, high partials die fast, felt-soft attack."""
    f, t = hz(n), tt(d)
    s = np.zeros_like(t)
    for k in range(1, 11):
        fk = f * k * np.sqrt(1 + 0.0004 * k * k)
        if fk > 9000:
            break
        s += (1 / k ** 1.45) * np.exp(-t * (0.45 + 0.6 * k)) * np.sin(2 * np.pi * fk * t + k)
    s *= (1 - np.exp(-t / 0.012)) * vel
    return release(s, 0.3)


def harp(n, vel=0.5, d=3.5):
    f, t = hz(n), tt(d)
    s = np.zeros_like(t)
    for k in range(1, 9):
        s += (1 / k ** 1.7) * np.exp(-t * (0.9 + 1.1 * k)) * np.sin(2 * np.pi * f * k * t)
    s *= (1 - np.exp(-t / 0.004)) * vel
    return release(s, 0.2)


def celesta(n, vel=0.3, d=3.0):
    f, t = hz(n), tt(d)
    ratios, decays, amps = [1, 2.0, 3.0, 4.16, 5.43], [1.2, 2.0, 3.2, 4.5, 6.0], [1, 0.35, 0.18, 0.12, 0.06]
    s = sum(a * np.exp(-t * dk) * np.sin(2 * np.pi * f * r * t) for r, dk, a in zip(ratios, decays, amps))
    s *= (1 - np.exp(-t / 0.003)) * vel
    return release(s, 0.2)


def bell(n, vel=0.35, d=5.0):
    f, t = hz(n), tt(d)
    ratios, decays, amps = [0.5, 1, 1.19, 1.56, 2.0, 2.74, 3.0], [0.4, 0.7, 1.0, 1.3, 1.6, 2.2, 2.6], [0.3, 1, 0.4, 0.3, 0.3, 0.15, 0.1]
    s = sum(a * np.exp(-t * dk) * np.sin(2 * np.pi * f * r * t) for r, dk, a in zip(ratios, decays, amps))
    s *= (1 - np.exp(-t / 0.006)) * vel
    return release(s, 0.4)


def bowed(n, d, vel=0.25, att=0.9, rel=1.4, bright=7.0, vib=0.0035, detune=0.0):
    """Cello/strings: additive saw, rolled-off highs, delayed vibrato, slow bow."""
    f, t = hz(n) * (1 + detune), tt(d + rel)
    vibr = 1 + vib * np.sin(2 * np.pi * 5.1 * t + rs.random() * 6) * np.clip((t - 0.4) / 0.8, 0, 1)
    ph = 2 * np.pi * f * np.cumsum(vibr) / SR
    s = np.zeros_like(t)
    for k in range(1, 16):
        if f * k > 8000:
            break
        s += (1 / k) * np.exp(-k / bright) * np.sin(k * ph)
    env = np.clip(t / att, 0, 1) ** 1.5
    env *= np.where(t > d, np.exp(-(t - d) / (rel / 4)), 1)
    return s * env * vel


def pad(notes, t0, d, vel=0.07, pan_spread=0.7):
    """String pad: each chord tone as two detuned bowed voices spread across the field."""
    for j, n in enumerate(notes):
        p = (j / max(1, len(notes) - 1) - 0.5) * 2 * pan_spread
        for dt in (-0.003, 0.0031):
            place(bowed(n, d, vel, att=1.8, rel=2.5, bright=5.0, vib=0.003, detune=dt), t0, p + dt * 30)


def sub(n, t0, d, vel=0.16):
    f, t = hz(n), tt(d + 2)
    env = np.clip(t / 1.2, 0, 1) * np.where(t > d, np.exp(-(t - d) / 0.6), 1)
    place(np.sin(2 * np.pi * f * t) * env * vel, t0, 0.0)


def shimmer(t0, d, notes, vel=0.05, rise=True):
    """A swell of high, soft partials (scan line, rewind)."""
    t = tt(d)
    env = (t / d) ** 2 if rise else (1 - t / d) ** 2
    env *= np.sin(np.pi * np.clip(t / d, 0, 1)) ** 0.3
    s = sum(np.sin(2 * np.pi * hz(n) * t + i) * (0.6 ** i) for i, n in enumerate(notes))
    place(s * env * vel, t0, -0.3)
    place(s * env * vel, t0 + 0.013, 0.3)


def reversed_bell(n, t_end, vel=0.25, d=1.6):
    s = bell(n, vel, d)[::-1].copy()
    place(s, t_end - d, rs.uniform(-0.5, 0.5))


# ---------- harmony, timed to the picture ----------
CH = {
    'D': ['D3', 'A3', 'E4', 'F#4'], 'Bm': ['B2', 'F#3', 'A3', 'D4'], 'G': ['G2', 'D3', 'B3', 'F#4'],
    'A': ['A2', 'E3', 'B3', 'C#4'], 'Em': ['E3', 'B3', 'D4', 'F#4'], 'F#m': ['F#2', 'C#3', 'E3', 'A3'],
    'Asus': ['A2', 'D3', 'E3', 'B3'], 'G2': ['G2', 'D3', 'A3', 'B3'],
}
ROOT = {'D': 'D2', 'Bm': 'B1', 'G': 'G1', 'A': 'A1', 'Em': 'E2', 'F#m': 'F#1', 'Asus': 'A1', 'G2': 'G1'}
PLAN = [  # (start, chord, length)
    (5.0, 'D', 6.0), (11.0, 'Bm', 6.0), (17.0, 'G', 6.0), (23.0, 'A', 6.0),
    (29.0, 'Em', 7.0), (36.0, 'Bm', 7.0), (43.0, 'G', 6.5), (49.5, 'D', 3.0), (52.2, 'Bm', 2.4), (54.6, 'Em', 2.6),
    (57.2, 'Asus', 2.4), (59.6, 'F#m', 5.6), (65.2, 'G', 5.4), (70.6, 'D', 4.8), (75.4, 'G2', 5.6),
    (81.0, 'Bm', 3.2), (84.2, 'Em', 6.0), (90.2, 'G', 3.0), (93.2, 'Asus', 2.0), (95.2, 'D', 12.8),
]
# opening: low drone under the point of light
place(bowed('D2', 5.5, 0.12, att=2.5, rel=2.0, bright=4.0), 0.3, 0.0)
place(bowed('A2', 5.0, 0.07, att=2.5, rel=2.0, bright=4.0), 0.8, 0.2)
place(piano('A4', 0.42, 6), 1.05, 0.1)
place(piano('F#5', 0.26, 6), 3.2, -0.15)

for t0, c, d in PLAN:
    pad(CH[c], t0, d, vel=0.06 if t0 < 95 else 0.075)
    sub(ROOT[c], t0, d, 0.13)
    # cello carries each root an octave up
    place(bowed(ROOT[c][:-1] + str(int(ROOT[c][-1]) + 1), d, 0.10, att=1.0, rel=1.8), t0, -0.25)

# slow felt-piano arpeggios under the explainer sections
ARP_BEAT = 60 / 66
for t0, c, d in PLAN:
    if t0 < 5 or t0 >= 95:
        continue
    tones = CH[c][1:] + [CH[c][1][:-1] + str(int(CH[c][1][-1]) + 1)]
    k, t = 0, t0
    while t < t0 + d - 0.3:
        n = tones[k % len(tones)]
        n = n[:-1] + str(int(n[-1]) + 1)
        place(piano(n, 0.13 + 0.03 * (k % 2 == 0), 3.5), t, rs.uniform(-0.45, 0.45))
        k += 1
        t += ARP_BEAT

# a sparse melody on felt piano
MEL = [(8.2, 'F#5', 0.3), (9.6, 'E5', 0.24), (10.6, 'D5', 0.26), (12.2, 'B4', 0.24), (13.6, 'C#5', 0.22),
       (14.8, 'D5', 0.26), (19.8, 'B4', 0.24), (21.2, 'D5', 0.26), (22.6, 'F#5', 0.27), (24.2, 'E5', 0.24),
       (31.4, 'G5', 0.24), (33.0, 'F#5', 0.22), (34.8, 'E5', 0.22), (38.0, 'D5', 0.24), (39.6, 'F#5', 0.24),
       (47.0, 'B4', 0.24), (48.4, 'D5', 0.26), (52.4, 'F#5', 0.24), (53.6, 'D5', 0.22), (55.0, 'B4', 0.22),
       (61.0, 'C#5', 0.24), (62.6, 'A4', 0.22), (66.0, 'B4', 0.24), (67.6, 'D5', 0.24),
       (86.0, 'B4', 0.22), (87.6, 'G4', 0.2)]
for t0, n, v in MEL:
    place(piano(n, v, 6), t0, 0.05)

# camera moves: soft low hits (piano low octave + swell), never sharp
for t0, n in [(18.5, 'G1'), (29.0, 'E2'), (43.0, 'G1'), (57.0, 'A1'), (70.6, 'D2'), (90.2, 'G1')]:
    place(piano(n, 0.35, 6), t0, 0.0)
    place(piano(n[:-1] + str(int(n[-1]) + 1), 0.25, 6), t0, 0.0)
    shimmer(t0 - 1.2, 1.3, ['D6', 'A6', 'E7'], vel=0.025)

# one harp pluck per pool as it appears
for i, n in enumerate(['D4', 'E4', 'F#4', 'A4', 'B4', 'D5']):
    place(harp(n, 0.4), 5.6 + i * 0.36 + 0.7, -0.6 + i * 0.24)

# the CoinGecko scan line
shimmer(16.8, 2.4, ['B5', 'F#6', 'D7'], vel=0.04)

# the field of 168 pools growing in: a quiet celesta sparkle, nearest first
spark = rng = np.random.default_rng(168)
for j in range(26):
    tj = 20.5 + 3.3 * (j / 25) ** 1.2
    n = rng.choice(['D6', 'E6', 'F#6', 'A6', 'B6', 'D7'])
    place(celesta(n, 0.07 + 0.05 * rng.random()), tj, rng.uniform(-0.8, 0.8))

# inside the pool: the bars draw themselves (every third bar a soft note, climbing)
scale = ['E4', 'F#4', 'G4', 'A4', 'B4', 'D5', 'E5', 'F#5', 'G5', 'A5', 'B5']
for j in range(11):
    place(celesta(scale[j], 0.12), 32.2 + j * 3 * 0.085 + 0.4, -0.5 + j * 0.1)
place(bell('B5', 0.18), 35.8, 0.2)                        # the live price settles

# the gap scene
place(harp('F#5', 0.35), 47.5, 0.2)                       # gap bracket
place(bowed('D3', 2.2, 0.14, att=0.8), 49.6, -0.3)        # costs settle
place(bowed('C#3', 1.0, 0.12, att=0.5), 51.0, -0.3)
place(piano('B3', 0.3, 5), 52.2, 0.3)                     # below zero
place(piano('D4', 0.2, 5), 52.25, 0.3)

# thirty signals cross Jupiter's gate: soft muted plucks, falling
for i in range(30):
    tc = 58 + i * 0.32 + 1.7
    n = ['A4', 'F#4', 'E4', 'C#4', 'E4', 'F#4'][i % 6]
    place(harp(n, 0.16, 1.2), tc, 0.3 + 0.2 * np.sin(i))

# the ring: four stations appear, one pluck each
for i, n in enumerate(['D5', 'F#5', 'A5', 'D6']):
    place(harp(n, 0.32), 73.6 + i * 0.38 + 0.2, -0.45 + i * 0.3)
# electron reaches each station
for tc, n in [(76.8, 'A5'), (78.8, 'B5')]:
    place(bell(n, 0.22), tc, 0.3)
place(bell('C6', 0.2), 80.8, -0.3)                        # repay: comes up short (a soft clash)
place(piano('B2', 0.3, 6), 81.0, 0.0)
# the rewind: reversed bells, descending, ending as everything snaps back
for j, n in enumerate(['B5', 'A5', 'F#5', 'D5']):
    reversed_bell(n, 82.6 + j * 0.45, 0.18)
shimmer(82.2, 2.0, ['F#6', 'D6', 'B5'], vel=0.035, rise=False)
place(piano('E2', 0.3, 6), 84.2, 0.0)

# the atom forms, letters draw (harp glissando up), lift into the closing line
for j, n in enumerate(['D4', 'E4', 'F#4', 'A4', 'B4', 'D5', 'E5', 'F#5', 'A5', 'B5', 'D6']):
    place(harp(n, 0.2 + 0.015 * j, 3), 93.2 + j * 0.17, -0.7 + j * 0.14)
for i, n in enumerate(['F#4', 'A4', 'D5']):              # cello lifts
    place(bowed(n, 1.9 if i < 2 else 6.0, 0.12, att=0.7, rel=2.0), 95.2 + i * 1.6, -0.2)
# final chord, ringing out under the logo
for j, n in enumerate(['D2', 'A2', 'D3', 'F#3', 'A3', 'E4', 'F#4', 'A4', 'D5']):
    place(piano(n, 0.22 if j < 3 else 0.17, 9.0), 100.1 + j * 0.03, -0.6 + j * 0.15)
place(bell('A5', 0.12, 7), 100.2, 0.35)
place(bell('D6', 0.09, 7), 100.4, -0.35)

# ---------- mix: reverb on everything, bass centred ----------
def ir(seed, rt60=3.4, d=4.2):
    t = tt(d)
    g = np.random.default_rng(seed).standard_normal(len(t)) * np.exp(-6.9 * t / rt60)
    g = sosfilt(butter(2, 5500, 'low', fs=SR, output='sos'), g)
    g[: int(0.018 * SR)] *= np.linspace(0, 1, int(0.018 * SR))   # pre-delay feel
    return g / np.sqrt(np.sum(g ** 2))

dry = np.stack([L, R])
# partly shared reverb tails, so the mix still holds together on a phone speaker (mono)
ia, ib, ic = ir(1), ir(2), ir(3)
irL, irR = 0.75 * ia + 0.66 * ic, 0.75 * ib + 0.66 * ic
wet = np.stack([fftconvolve(L, irL)[:N], fftconvolve(R, irR)[:N]])
mix = dry * 0.85 + wet * 0.45
# keep lows centred: mono below 140 Hz
lo = sosfilt(butter(4, 140, 'low', fs=SR, output='sos'), mix, axis=1)
mix = mix - lo + lo.mean(axis=0, keepdims=True)
mix = sosfilt(butter(2, 28, 'high', fs=SR, output='sos'), mix, axis=1)
# gentle fade at the very end
fade = np.ones(N); fl = int(2.0 * SR); fade[-fl:] = np.linspace(1, 0, fl) ** 2
mix *= fade
mix /= np.max(np.abs(mix)) / 0.7

from scipy.io import wavfile
out = sys.argv[1] if len(sys.argv) > 1 else 'score.wav'
wavfile.write(out, SR, (mix.T * 32767).astype(np.int16))
print('wrote', out, f'{DUR:.0f}s')
