#!/usr/bin/env python3
"""A long, steady track for SYNC tests on real decks.

    tools/deckbench/sync_track.py out.wav [--bpm 128] [--mins 10] [--rate 48000]

Real tracks run out (2-3 minutes) before a SYNC run says much, and a loud
master clips a recording interface. This one is minutes long, at one exact
tempo from its first beat (0.5 s in), and peaks near -12 dBFS:

- a kick on every beat (a 120 -> 45 Hz sweep), so a deck's analysis finds
  the grid and the downbeat (beat 1 of each bar is louder, with a bass note);
- a 3 ms 2 kHz click on every beat, its start exactly on the beat, for
  timing a recording (drift.onsets, heard_sync.py) to well under a ms;
- a closed hat between beats, so it is a groove to listen to as well.

Prints the beat period and where beat 1 lies, to check a deck's grid
against.
"""
import argparse, wave

import numpy as np


def make(bpm, mins, rate):
    n = int(mins * 60 * rate)
    x = np.zeros(n, dtype=np.float32)
    period = 60.0 / bpm * rate
    first = int(0.5 * rate)

    t = np.arange(int(0.25 * rate)) / rate
    f = 45 + 75 * np.exp(-t / 0.03)                       # 120 -> 45 Hz
    kick = np.sin(2 * np.pi * np.cumsum(f) / rate) * np.exp(-t / 0.12)
    k = np.arange(int(0.003 * rate))
    click = np.sin(2 * np.pi * 2000 * k / rate) * np.exp(-k / (0.0008 * rate))
    h = np.arange(int(0.04 * rate))
    hat = np.random.default_rng(1).standard_normal(len(h)) * np.exp(-h / (0.008 * rate))
    hat = np.diff(hat, prepend=0.0)                       # brighter
    tb = np.arange(int(period)) / rate
    bass = np.sin(2 * np.pi * 55 * tb) * np.minimum(1, tb / 0.01) * np.exp(-tb / 0.3)

    def add(at, sig, g):
        end = min(n, at + len(sig))
        if at < n:
            x[at:end] += g * sig[:end - at]

    b = 0
    while True:
        at = first + int(round(b * period))
        if at >= n:
            break
        down = b % 4 == 0
        add(at, kick, 0.20 if down else 0.15)
        add(at, click, 0.12 if down else 0.08)
        if down:
            add(at, bass, 0.06)
        add(at + int(round(period / 2)), hat, 0.025)
        b += 1
    return x, b, period, first


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("out")
    ap.add_argument("--bpm", type=float, default=128.0)
    ap.add_argument("--mins", type=float, default=10.0)
    ap.add_argument("--rate", type=int, default=48_000)
    a = ap.parse_args()
    x, beats, period, first = make(a.bpm, a.mins, a.rate)
    peak = float(np.abs(x).max())
    pcm = (np.clip(x, -1, 1) * 32767).astype("<i2")
    with wave.open(a.out, "wb") as w:
        w.setnchannels(2); w.setsampwidth(2); w.setframerate(a.rate)
        w.writeframes(np.repeat(pcm, 2).tobytes())
    print(f"{a.out}: {a.mins:g} min at {a.bpm:g} BPM, {beats} beats, beat 1 at {first / a.rate:.3f} s, "
          f"period {period / a.rate * 1000:.4f} ms, peak {20 * np.log10(peak):.1f} dBFS")


if __name__ == "__main__":
    main()
