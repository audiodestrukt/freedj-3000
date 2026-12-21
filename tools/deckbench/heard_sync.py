#!/usr/bin/env python3
"""Sync as heard: two decks' audio, recorded together, compared beat by beat.

    tools/deckbench/heard_sync.py rec.wav [--a 1/2] [--b 3/4] [--bpm 126] [--win 4]

One interface records both decks at once (the reference deck on inputs
`--a`, the deck under test on `--b`), so one clock times both and no packet,
network or reported latency is in the result. Each deck's low end (the
kick, 40-160 Hz) is turned into an onset envelope at 1 kHz; over each
`--win`-second window the envelopes are cross-correlated within half a
beat either way, and the peak is how far B is behind A in that window.

Prints, per window, B's offset in ms (positive = B late), then the mean,
the spread and the drift (ms per minute) over the whole recording. Same
track on both decks gives the cleanest answer; different tracks work if
both have a four-on-the-floor kick.
"""
import argparse, sys, wave

import numpy as np

ENV_RATE = 1000


def pair(s):
    a, b = (int(x) for x in s.split("/"))
    return a - 1, b - 1


def envelope(x, rate):
    """Onset strength of the low end, at ENV_RATE."""
    spec = np.fft.rfft(x)
    f = np.fft.rfftfreq(len(x), 1 / rate)
    spec[(f < 40) | (f > 160)] = 0
    low = np.fft.irfft(spec, len(x))
    hop = rate // ENV_RATE
    n = len(low) // hop
    e = np.sqrt((low[: n * hop].reshape(n, hop) ** 2).mean(axis=1))
    e = np.log1p(1000 * e)
    d = np.diff(e, prepend=e[0])
    return np.maximum(d, 0)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("wav")
    ap.add_argument("--a", type=pair, default=pair("1/2"), help="reference deck's inputs")
    ap.add_argument("--b", type=pair, default=pair("3/4"), help="deck under test's inputs")
    ap.add_argument("--bpm", type=float, default=126.0, help="roughly: limits the search to half a beat")
    ap.add_argument("--win", type=float, default=4.0)
    a = ap.parse_args()
    w = wave.open(a.wav)
    ch, rate, n = w.getnchannels(), w.getframerate(), w.getnframes()
    x = np.frombuffer(w.readframes(n), dtype="<i2").reshape(-1, ch).astype(np.float32) / 32768
    A = x[:, a.a[0]] + x[:, a.a[1]]
    B = x[:, a.b[0]] + x[:, a.b[1]]
    for name, s in (("A", A), ("B", B)):
        pk = np.abs(s).max()
        if pk < 0.01:
            sys.exit(f"deck {name} is silent (peak {20 * np.log10(max(pk, 1e-6)):.0f} dBFS)")
    ea, eb = envelope(A, rate), envelope(B, rate)
    half = int(30.0 / a.bpm * ENV_RATE)          # half a beat, in envelope samples
    win = int(a.win * ENV_RATE)
    rows = []
    for s in range(half, len(ea) - win - half, win // 2):
        ra = ea[s:s + win]
        if ra.std() == 0:
            continue
        best, lag = -1.0, 0
        for k in range(-half, half + 1):
            rb = eb[s + k:s + k + win]
            c = float(np.dot(ra - ra.mean(), rb - rb.mean()) / (ra.std() * rb.std() * win + 1e-12))
            if c > best:
                best, lag = c, k
        rows.append((s / ENV_RATE, lag * 1000.0 / ENV_RATE, best))
    if not rows:
        sys.exit("recording too short")
    t, ms, corr = (np.array(c) for c in zip(*rows))
    good = corr > 0.3
    for ti, mi, ci in rows:
        print(f"{ti:7.1f} s  B {mi:+6.1f} ms  (match {ci:.2f}){'' if ci > 0.3 else '  ← ignored'}")
    if good.sum() < 3:
        sys.exit("the two decks' kicks don't line up anywhere: same tempo? both playing?")
    slope = np.polyfit(t[good], ms[good], 1)[0] * 60 if good.sum() > 2 else 0.0
    print(f"\nB is {ms[good].mean():+.1f} ms behind A (spread ±{ms[good].std():.1f} ms, "
          f"drift {slope:+.2f} ms/min) over {good.sum()} of {len(rows)} windows")


if __name__ == "__main__":
    main()
