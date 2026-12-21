#!/usr/bin/env python3
"""SYNC on a deck that is not this machine (a handheld), against a real master.

    tools/deckbench/remote_deck.py --deck 192.168.68.58 --ours 192.168.68.55 \
        [--device hw:0,0 --channels 4 --pair 1/2] [--secs 180] [--keep DIR]
    tools/deckbench/remote_deck.py --selftest

realdeck.py runs OpenDeck here; this one only listens. The deck under test
(`--ours`) plays a click track (drift.click_track, at the master's tempo)
with SYNC on, its output on `--pair` of a recording interface here; the
master (`--deck`: a Pioneer deck, MASTER, SYNC off) only has to be on the
network, its sound is not recorded (an XDJ's line out clips most
interfaces). Its beat packets (UDP 50001) give the master's beat timeline,
a line re-fitted over every 30 s; each recorded click is measured against
it.

Prints the clicks' offset from the master's beats: mean, spread round the
fitted line, the slope (ms/min) and the typical (median) beat-to-beat change.
A sawtooth (slides between corrections, then snaps back) shows as a typical
step well under half the spread; random wobble steps about the spread, and the per-click series is saved
(clicks.tsv) to plot. The absolute offset includes the recorder's and the
network's delays: the slope, the spread and the shape are what count.
"""
import argparse, json, subprocess, sys, tempfile, time, wave
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from drift import onsets, fit  # noqa: E402
from realdeck import Beats, err_against  # noqa: E402


def first_copies(rows):
    """A machine on several interfaces hears each broadcast once per
    interface; an OpenDeck sends each beat twice (broadcast + unicast):
    keep the first copy of every beat."""
    last, kept = {}, []
    for r in sorted(rows):
        key = (r[1], r[2])
        if r[0] - last.get(key, -1.0) > 0.1:
            kept.append(r)
            last[key] = r[0]
    return kept


def analyse(clicks, master, bpm):
    """Each click's offset (ms) from the master's nearest beat, and the
    summary.  `clicks`: wall-clock times; `master`: beat rows."""
    e = err_against(clicks, master)
    ok = ~np.isnan(e)
    t, e = np.asarray(clicks)[ok], e[ok]
    if len(t) < 8:
        return None, None
    f = fit(t, e, bpm)
    ms = (np.unwrap(e * 2 * np.pi) / (2 * np.pi))
    ms = (ms - np.round(np.median(ms))) * 60000.0 / bpm
    step = np.diff(ms)
    # A typical beat-to-beat step (the median: a sawtooth's snap-backs are
    # few and must not count): random wobble steps about the spread each
    # beat, a slide only a fraction of it.
    f.update(step_ms=float(np.median(np.abs(step))), p90_ms=float(np.percentile(np.abs(ms - ms.mean()), 90)),
             max_dev_ms=float(np.abs(ms - ms.mean()).max()))
    return f, np.column_stack([t - t[0], ms])


def report(f, bpm, jitter):
    print(f"master {bpm:.2f} BPM (its beat packets here ±{jitter:.1f} ms)")
    print(f"clicks: {f['n']}  mean {f['mean_ms']:+.1f} ms  spread ±{f['spread_ms']:.2f} ms  "
          f"90 % within ±{f['p90_ms']:.1f} ms  worst {f['max_dev_ms']:.1f} ms  slope {f['slope_ms_min']:+.2f} ms/min")
    saw = f["step_ms"] < 0.5 * f["spread_ms"]
    print(f"typical beat-to-beat change {f['step_ms']:.2f} ms: "
          + ("much smaller than the spread → slow slides (a sawtooth / drift between corrections)"
             if saw else "about the spread → jitter, no slide between corrections"))


def selftest():
    """A deck sliding 6 ms between corrections every 8 beats (a sawtooth)
    must read as one; one wobbling at random must not."""
    bpm, period = 126.0, 60.0 / 126.0
    master = [(1000.0 + k * period, "m", 2, bpm, 1.0, k % 4 + 1) for k in range(400)]
    rng = np.random.default_rng(1)
    k = np.arange(20, 380)
    saw = 1000.0 + k * period + 0.010 + 0.006 * ((k % 8) / 8.0)
    f, _ = analyse(saw, master, bpm)
    assert f and f["step_ms"] < 0.5 * f["spread_ms"], f
    assert abs(f["slope_ms_min"]) < 0.5, f
    noisy = 1000.0 + k * period + 0.010 + rng.normal(0, 0.002, len(k))
    f2, _ = analyse(noisy, master, bpm)
    assert f2 and f2["step_ms"] > 0.8 * f2["spread_ms"], f2
    assert abs(f2["mean_ms"] - 10.0) < 1.0, f2
    drift = 1000.0 + k * period + 0.010 + (k * period) * 0.002 / 60.0   # +2 ms/min
    f3, _ = analyse(drift, master, bpm)
    assert abs(f3["slope_ms_min"] - 2.0) < 0.2, f3
    print("selftest ok: a sawtooth reads as one, jitter as jitter, a drift as its slope")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--deck", help="the master's address (MASTER, SYNC off)")
    ap.add_argument("--ours", help="the deck under test's address")
    ap.add_argument("--device", default="hw:0,0")
    ap.add_argument("--channels", type=int, default=4)
    ap.add_argument("--pair", default="1/2", help="inputs the deck under test is on")
    ap.add_argument("--rate", type=int, default=48000)
    ap.add_argument("--secs", type=float, default=180.0)
    ap.add_argument("--keep")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        return selftest()
    if not (a.deck and a.ours):
        ap.error("--deck and --ours")
    work = Path(a.keep or tempfile.mkdtemp(prefix="deckbench-remote-")).resolve()
    work.mkdir(parents=True, exist_ok=True)
    beats = Beats(); beats.start()
    wav = work / "rec.wav"
    t_rec = time.time()
    subprocess.run(["arecord", "-q", "-D", a.device, "-c", str(a.channels), "-r", str(a.rate), "-f", "S16_LE",
                    "-d", str(int(a.secs)), str(wav)], check=True)
    beats.stop = True; beats.join()
    w = wave.open(str(wav))
    x = np.frombuffer(w.readframes(w.getnframes()), "<i2").reshape(-1, a.channels).astype(np.int32)
    l, r = (int(c) - 1 for c in a.pair.split("/"))
    mono = np.clip((x[:, l] + x[:, r]) // 2, -32768, 32767).astype("<i2")
    mono.tofile(work / "pair.raw")
    rows = first_copies(beats.rows)
    master = [r for r in rows if r[1] == a.deck]
    ours = [r for r in rows if r[1] == a.ours]
    json.dump(dict(t_rec=t_rec, rate=a.rate), open(work / "meta.json", "w"))
    np.savetxt(work / "beats.tsv", np.array([(r[0], r[2], r[3], r[4], r[5], int(r[1] == a.deck)) for r in rows]) if rows
               else np.zeros((0, 6)), fmt="%.5f", header="t player bpm pitch beat_in_bar is_master")
    if len(master) < 20:
        sys.exit(f"only {len(master)} beats from {a.deck}: is it playing, and on this network?")
    bpm = float(np.median([m[3] * m[4] for m in master]))
    jit = np.diff([m[0] for m in master])
    jitter = float(np.std(jit - np.median(jit)) * 1000)
    clicks = onsets(work / "pair.raw", t_rec, a.rate)
    print(f"{len(clicks)} clicks recorded, {len(master)} master beats, {len(ours)} beats from the deck under test")
    f, series = analyse(clicks[clicks > t_rec + 5], master, bpm)
    if not f:
        sys.exit("too few clicks against the master's beats (is the deck under test playing the click track, synced?)")
    np.savetxt(work / "clicks.tsv", series, fmt="%.4f", header="t_s offset_ms")
    if ours:
        lf, _ = analyse([o[0] for o in ours], master, bpm)
        if lf:
            print(f"its beat packets: mean {lf['mean_ms']:+.1f} ms, spread ±{lf['spread_ms']:.2f} ms, slope {lf['slope_ms_min']:+.2f} ms/min")
    report(f, bpm, jitter)
    json.dump(f, open(work / "result.json", "w"), indent=1)
    print(f"recording, beats and per-click offsets: {work}")


if __name__ == "__main__":
    main()
