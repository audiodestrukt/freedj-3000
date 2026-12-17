#!/usr/bin/env python3
"""Two decks recorded together, compared click by click.

    tools/deckbench/two_deck_clicks.py rec.wav [--follower 1/2] [--master 3/4]
                                       [--channels 4] [--skip 0] [--bpm 128]

Both decks play tools/deckbench/sync_track.py's track (a 3 ms 2 kHz click
on every beat), one synced to the other; both outputs go into one
interface, so whatever the interface adds is the same for both and drops
out. Each of the master's clicks is found in the 1.2-4 kHz band (the kick
filtered out); the follower's is located by matching the master's click
waveform against the follower's signal near it, so a click smeared by a
stretcher is timed by its whole shape, not by where one bump crosses a
threshold (a threshold timed 1 beat in 7 a full stretcher block late).

Prints the follower's offset from the master (median, spread, slope, the
beat-to-beat step), and each deck's own click-to-click intervals: whichever
deck has the uneven intervals is the one that moved. A run of beats a
fixed amount late is shown as a strip (X = more than 5 ms off).
"""
import argparse, sys, wave

import numpy as np
from numpy.fft import irfft, rfft


def band(sig, rate):
    F = rfft(sig)
    f = np.fft.rfftfreq(len(sig), 1 / rate)
    F[(f < 1200) | (f > 4000)] = 0
    return irfft(F, len(sig))


def master_clicks(y, rate):
    env = np.abs(y)
    thr = 0.3 * np.percentile(env, 99.99)
    out, last = [], -10**9
    for i in np.flatnonzero(env > thr):
        if i - last > rate * 0.2:
            out.append(i)
        last = i
    return np.array(out)


def locate(y, around, tpl, rate, before=0.010, after=0.060):
    """Where `tpl` best matches `y` near each sample in `around` (s)."""
    pre, post = int(before * rate), int(after * rate)
    out = []
    for i in around:
        seg = y[max(0, i - pre):i + post]
        if i - pre < 0 or len(seg) < len(tpl) + 10:
            out.append(np.nan)
            continue
        c = np.correlate(seg, tpl, "valid")
        k = float(np.argmax(c))
        j = int(k)
        if 0 < j < len(c) - 1:
            a, b, cc = c[j - 1], c[j], c[j + 1]
            if a - 2 * b + cc != 0:
                k = j + 0.5 * (a - cc) / (a - 2 * b + cc)
        out.append((i - pre + k) / rate)
    return np.array(out)


def analyse(x, rate, fol, mas, bpm_hint=None):
    yf = band(x[:, fol].sum(axis=1), rate)
    ym = band(x[:, mas].sum(axis=1), rate)
    idx = master_clicks(ym, rate)
    if len(idx) < 8:
        return None
    k = idx[min(5, len(idx) - 1)]
    tpl = ym[k - int(0.001 * rate):k + int(0.012 * rate)]
    tm = locate(ym, idx, tpl, rate, before=0.003, after=0.020)
    tf = locate(yf, idx, tpl, rate)
    ok = ~np.isnan(tm) & ~np.isnan(tf)
    tm, tf = tm[ok], tf[ok]
    off = (tf - tm) * 1000
    period = np.median(np.diff(tm))
    return dict(t=tm, off=off, period=period,
                iv_master=np.diff(tm) * 1000 - period * 1000,
                iv_follower=np.diff(tf) * 1000 - period * 1000)


def report(r):
    off, t = r["off"], r["t"]
    med = float(np.median(off))
    dev = np.abs(off - med)
    a = np.sort(dev)
    q = lambda p: a[min(len(a) - 1, int(p * len(a)))]
    print(f"{len(off)} beats over {t[-1] - t[0]:.0f} s, {60 / r['period']:.2f} BPM")
    print(f"follower vs master: {med:+.2f} ms; round it: 50% within {q(.5):.2f} ms, 90% {q(.9):.2f}, "
          f"99% {q(.99):.2f}, worst {a[-1]:.2f}")
    print(f"slope {np.polyfit(t, off, 1)[0] * 60:+.3f} ms/min; beat-to-beat step {np.median(np.abs(np.diff(off))):.2f} ms")
    for name in ("master", "follower"):
        iv = r["iv_" + name]
        bad = np.abs(iv) > 3
        print(f"{name}'s own beat intervals: {bad.sum()} more than 3 ms off a beat"
              + (f" (e.g. {np.round(iv[bad][:8], 1).tolist()})" if bad.any() else ""))
    strip = "".join("X" if d > 5 else "." for d in dev)
    if "X" in strip:
        print("beats more than 5 ms off (X), in order:")
        for i in range(0, len(strip), 80):
            print("  " + strip[i:i + 80])


def selftest():
    """A follower 9 ms behind with a 10 ms slip every 20 beats, smeared:
    the offset, the slips and which deck moved must all come out."""
    rate, bpm = 48_000, 128.0
    n = rate * 40
    x = np.zeros((n, 4), np.float32)
    period = 60 / bpm
    k = np.arange(int(0.003 * rate))
    click = np.sin(2 * np.pi * 2000 * k / rate) * np.exp(-k / (0.0008 * rate))
    smear = np.convolve(click, np.hanning(64) / 16)[:len(click) + 40]
    for b in range(1, int(40 / period) - 1):
        tm = int(b * period * rate)
        x[tm:tm + len(click), 2:4] += 0.5 * click[:, None]
        late = 0.009 + (0.010 if b % 20 in (0, 1, 2) else 0.0)
        tf = tm + int(late * rate)
        x[tf:tf + len(smear), 0:2] += 0.2 * smear[:, None]
    r = analyse(x, rate, [0, 1], [2, 3])
    med = np.median(r["off"])
    assert abs(med - 9.6) < 1.0, med
    assert (np.abs(r["off"] - med) > 5).sum() >= 6, r["off"]
    assert (np.abs(r["iv_master"]) > 3).sum() == 0
    assert (np.abs(r["iv_follower"]) > 3).sum() >= 4
    print("selftest ok: the offset, the slips, and that the follower moved")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("wav", nargs="?")
    ap.add_argument("--follower", default="1/2")
    ap.add_argument("--master", default="3/4")
    ap.add_argument("--skip", type=float, default=0.0, help="seconds to leave out at the start")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if not a.wav:
        ap.error("a recording, or --selftest")
    w = wave.open(a.wav)
    rate, ch = w.getframerate(), w.getnchannels()
    x = np.frombuffer(w.readframes(w.getnframes()), "<i2").reshape(-1, ch).astype(np.float32) / 32768
    x = x[int(a.skip * rate):]
    pick = lambda s: [int(c) - 1 for c in s.split("/")]
    r = analyse(x, rate, pick(a.follower), pick(a.master))
    if r is None:
        sys.exit("too few clicks from the master")
    report(r)


if __name__ == "__main__":
    main()
