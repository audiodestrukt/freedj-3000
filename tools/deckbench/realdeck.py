#!/usr/bin/env python3
"""SYNC against a real Pioneer deck: does OpenDeck stay on its beat?

    tools/deckbench/realdeck.py --iface eno1 [--deck 192.168.68.61] [--secs 180]
                                [--only desktop,r36] [--keep DIR]

drift.py's measurement with a real player as tempo master in place of the
Deckbench CDJ. The deck must already be on the network, PLAYING and MASTER
(this never takes master: OpenDeck presses SYNC only). For each
configuration OpenDeck joins the network on `--iface` (player 3 unless
--player), plays a 120 BPM click track, presses SYNC and runs for `--secs`.

The master's beat timeline is fitted from its beat packets (UDP 50001, one
per beat, the deck's own clock): a straight line through their arrival
times, re-fitted every 30 s so a tempo nudge on the deck is followed.
Against it:

  link   OpenDeck's own beat packets (what the deck syncs to and draws);
  audio  the clicks OpenDeck plays, recorded off a null sink.

Same pass marks as drift.py (slope under 2 ms/min, worst link error under
0.05 beat, audio wobble under 10 ms). The deck's beat packets leave a few
ms before its audio and the network adds its own, so the audio's absolute
offset is indicative; the slope and the wobble are the numbers that count.

Linux; needs xvfb-run, pactl and parec. On a shared network: SYNC only.
"""
import argparse, json, os, signal, socket, struct, subprocess, sys, tempfile, threading, time
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from drift import CONFIGS, LIMITS, SINK, CLICK_BPM, click_track, onsets, fit, Drift  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
SETTLE = 10.0
WINDOW = 30.0          # seconds of master beats per timeline fit


class Beats(threading.Thread):
    """Every beat packet on the network: (arrival, ip, player, bpm, pitch, beat in bar)."""

    def __init__(self):
        super().__init__(daemon=True)
        self.s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
        self.s.bind(("", 50001))
        self.s.settimeout(0.2)
        self.rows, self.stop = [], False

    def run(self):
        while not self.stop:
            try:
                d, a = self.s.recvfrom(2048)
            except socket.timeout:
                continue
            t = time.time()
            if d[:10] != b"Qspt1WmJOL" or d[10] != 0x28 or len(d) < 0x60:
                continue
            pitch = struct.unpack(">I", d[0x54:0x58])[0] / 0x100000
            bpm = struct.unpack(">H", d[0x5a:0x5c])[0] / 100.0
            self.rows.append((t, a[0], d[0x21], bpm, pitch, d[0x5c]))


def timeline(rows):
    """(t0, beat0, bpm) for a stretch of one player's beats: a line through their times."""
    t = np.array([r[0] for r in rows])
    if len(t) < 8:
        return None
    period = np.median(np.diff(t))
    n = np.round((t - t[0]) / period)
    a, c = np.polyfit(n, t, 1)
    return (c, 0.0, 60.0 / a)


def err_against(times, rows, window=WINDOW):
    """Each time's distance (beats) from the master's nearest beat, the
    master's line fitted over the `window` seconds around it."""
    mt = np.array([r[0] for r in rows])
    out = []
    for x in times:
        sel = [r for r, tt in zip(rows, mt) if abs(tt - x) <= window / 2]
        # No master beat within a second of it (the deck paused, or the
        # master moved): nothing to measure against.
        if not sel or min(abs(r[0] - x) for r in sel) > 1.0 or np.max(np.diff([r[0] for r in sel] or [0])) > 1.0:
            out.append(np.nan); continue
        tl = timeline(sel)
        if not tl:
            out.append(np.nan); continue
        t0, b0, bpm = tl
        b = b0 + (x - t0) * bpm / 60.0
        out.append(b - np.round(b))
    return np.array(out)


def run(a, name, cfg, work, cal):
    rate = cfg["rate"]
    track = work / f"click-{CLICK_BPM:g}-{cfg.get('track_rate', rate)}.wav"
    if not track.exists():
        click_track(track, cfg.get("track_rate", rate))
    out = work / name
    out.mkdir(exist_ok=True)
    quit_at = a.secs + SETTLE + 25
    script = f"4:play; 6:sync; {quit_at}:quit"
    env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}
    env.update(XDG_DATA_HOME=str(out / "xdg"), XDG_CONFIG_HOME=str(out / "xdg"), OPENDECK_LINK_IFACE=a.iface,
               OPENDECK_STEMS="0", OPENDECK_AUTOPLAY="0", OPENDECK_SCRIPT=script, OPENDECK_DVS="off",
               PULSE_SINK=SINK, PIPEWIRE_NODE=SINK, RUST_LOG="info,wgpu=off,naga=off", **cfg["env"])
    env.pop("OPENDECK_MASTER", None)
    cmd = ["xvfb-run", "-a", "-s", "-screen 0 1700x1000x24", a.opendeck, "--player", str(a.player), "--link-send", str(track)]
    if cfg.get("cpus"):
        cmd = ["taskset", "-c", cfg["cpus"]] + cmd
    beats = Beats(); beats.start()
    rec_path = out / "audio.raw"
    with open(rec_path, "wb") as rec_out, open(out / "opendeck.log", "w") as log:
        rec = subprocess.Popen(["parec", "-d", f"{SINK}.monitor", "--rate", str(rate), "--format=s16le",
                                "--channels=1", "--latency-msec=5"], stdout=rec_out)
        time.sleep(0.5)
        t_rec = time.time() - 0.5
        t_launch = time.time()
        od = subprocess.Popen(cmd, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            od.wait(timeout=quit_at + 30)
        except subprocess.TimeoutExpired:
            pass
        finally:
            try:
                os.killpg(od.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            od.wait()
            rec.kill(); rec.wait()
    beats.stop = True; beats.join()
    rows = beats.rows
    np.savetxt(out / "beats.tsv", np.array([(r[0], r[2], r[3], r[4], r[5], int(r[1] == a.deck)) for r in rows]) if rows else np.zeros((0, 6)),
               fmt="%.5f", header="t player bpm pitch beat_in_bar is_deck")
    json.dump(dict(t_rec=t_rec, t_launch=t_launch, rate=rate, cal=cal), open(out / "meta.json", "w"))
    return judge(a, name, out)


def judge(a, name, out):
    """Score a run from what it left in `out` (beats.tsv, audio.raw, meta.json)."""
    m = json.load(open(out / "meta.json"))
    t_rec, t_launch, rate, cal = m["t_rec"], m["t_launch"], m["rate"], m["cal"]
    rec_path = out / "audio.raw"
    b = np.atleast_2d(np.loadtxt(out / "beats.tsv"))
    rows = [(r[0], a.deck if r[5] else "?", int(r[1]), r[2], r[3], int(r[4])) for r in b if len(r) == 6]
    # A machine with several interfaces on the deck's subnet hears each
    # broadcast once per interface: keep the first copy of every beat.
    last, kept = {}, []
    for r in sorted(rows):
        if r[0] - last.get((r[1], r[2]), -1.0) > 0.1:
            kept.append(r)
            last[(r[1], r[2])] = r[0]
    rows = kept
    master = [r for r in rows if r[1] == a.deck]
    ours = [r for r in rows if r[1] != a.deck and r[2] == a.player]
    if len(master) < 20:
        return name, False, f"only {len(master)} beats from the deck at {a.deck}: is it playing?", {}
    mbpm = float(np.median([r[3] * r[4] for r in master]))
    on = onsets(rec_path, t_rec - cal, rate)
    # When SYNC took: from OpenDeck's beat packets if this machine hears them
    # (it sends status to each player, not by broadcast), else from its clicks
    # coming at the master's tempo.
    synced = [r[0] for r in ours if abs(r[3] * r[4] - mbpm) < 0.05]
    if not synced and len(on) > 8:
        per = np.diff(on)
        at = np.flatnonzero(np.abs(60.0 / per - mbpm) < 0.3)
        synced = [float(on[at[0] + 1])] if len(at) else []
    if not synced:
        return name, False, f"OpenDeck never matched the deck's {mbpm:.2f} BPM (see opendeck.log)", {}
    from_t = synced[0] + SETTLE
    lt = np.array([r[0] for r in ours if r[0] >= from_t])
    le = err_against(lt, master)
    ok = ~np.isnan(le)
    lf = fit(lt[ok], le[ok], mbpm) if ok.sum() >= 4 else None
    on = on[on >= from_t]
    ae = err_against(on, master)
    ok = ~np.isnan(ae)
    af = fit(on[ok], ae[ok], mbpm) if ok.sum() >= 4 else None
    jit = np.diff([r[0] for r in master])
    res = {"master_bpm": mbpm, "master_beat_jitter_ms": float(np.std(jit - np.median(jit)) * 1000), "link": lf, "audio": af,
           "cal_ms": cal * 1000, "time_to_sync_s": synced[0] - t_launch}
    json.dump(res, open(out / "result.json", "w"), indent=1)
    if not af:
        return name, False, f"too little to measure: audio {len(on)} clicks", res
    why = []
    if lf and abs(lf["slope_ms_min"]) > LIMITS["slope_ms_min"]:
        why.append(f"link drifts {lf['slope_ms_min']:+.1f} ms/min")
    if lf and lf["worst_beat"] > LIMITS["link_worst_beat"]:
        why.append(f"link worst {lf['worst_beat']:.3f} beat")
    if abs(af["slope_ms_min"]) > LIMITS["slope_ms_min"]:
        why.append(f"audio drifts {af['slope_ms_min']:+.1f} ms/min")
    if af["spread_ms"] > LIMITS["audio_spread_ms"]:
        why.append(f"audio wobbles ±{af['spread_ms']:.1f} ms")
    link = (f"link {lf['mean_ms']:+.1f} ms (worst {lf['worst_beat']:.3f} beat), {lf['slope_ms_min']:+.2f} ms/min; "
            if lf else "link not heard here; ")
    detail = (f"master {mbpm:.2f} BPM (beat packets ±{res['master_beat_jitter_ms']:.1f} ms); {link}"
              f"audio {af['mean_ms']:+.1f} ms ±{af['spread_ms']:.1f}, {af['slope_ms_min']:+.2f} ms/min ({af['n']} clicks)")
    return name, not why, detail + ("" if not why else "  ← " + "; ".join(why)), res


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--opendeck", default=str(ROOT / "target/release/opendeck"))
    ap.add_argument("--iface", required=True, help="the interface the deck is on (OPENDECK_LINK_IFACE)")
    ap.add_argument("--deck", default="192.168.68.61", help="the master deck's address")
    ap.add_argument("--player", type=int, default=3)
    ap.add_argument("--secs", type=float, default=180.0)
    ap.add_argument("--only", type=lambda v: v.split(","), default=["desktop", "r36"])
    ap.add_argument("--keep")
    ap.add_argument("--rejudge", help="score the runs already in this --keep folder again; nothing is played")
    a = ap.parse_args()
    if a.rejudge:
        for n in a.only:
            name, ok, detail, _ = judge(a, n, Path(a.rejudge) / n)
            print(f"{'PASS' if ok else 'FAIL':5s} {name:9s} {detail}", flush=True)
        return
    work = Path(a.keep or tempfile.mkdtemp(prefix="deckbench-realdeck-")).resolve()
    work.mkdir(parents=True, exist_ok=True)
    mod = subprocess.run(["pactl", "load-module", "module-null-sink", f"sink_name={SINK}", "rate=48000"],
                         capture_output=True, text=True, check=True).stdout.strip()
    results = []
    try:
        d = Drift(a, work)
        cal = d.calibrate(48000)
        print(f"recorder latency {cal * 1000:.1f} ms (taken off the audio times)", flush=True)
        for n in a.only:
            name, ok, detail, _ = run(a, n, CONFIGS[n], work, cal)
            results.append((name, ok))
            print(f"{'PASS' if ok else 'FAIL':5s} {name:9s} {detail}", flush=True)
    finally:
        subprocess.run(["pactl", "unload-module", mod])
    failed = [n for n, ok in results if not ok]
    print(f"\n{len(results) - len(failed)} passed" + (f"; FAILED: {', '.join(failed)}" if failed else "")
          + f"\nrecordings, logs and results: {work}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
