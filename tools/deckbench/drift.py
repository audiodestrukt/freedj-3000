#!/usr/bin/env python3
"""SYNC over minutes: does a synced OpenDeck stay on the master's beat?

    tools/deckbench/drift.py [--secs 90] [--only desktop,r36,...] [--keep DIR]
    make link-drift-suite

suite.py's `sync` check looks once, seven seconds after SYNC. Drift is a
slope, and a deck that plays its beats in one place while its packets say
another sounds out of sync with every packet right. This runs a Deckbench
CDJ as tempo master at 126 BPM and OpenDeck beside it on the loopback,
SYNC on, playing a 120 BPM click track (so the stretcher runs at +5 %),
for `--secs`, and measures two things against the master's beat timeline:

  link   the beats OpenDeck sends, as the bench sees them (what a CDJ
         syncs to and draws);
  audio  the clicks OpenDeck actually plays, recorded off its null sink
         (what the crowd hears).

For each: the mean offset (beats), the worst moment, and the slope (ms of
drift per minute, from a straight-line fit).  A deck passes when the slope
is under 2 ms/min, the worst link error under 0.05 beat, the audio wobble
(spread round the fitted line) under 10 ms, and the audio sits within
40 ms of the master's beat.  The audio's absolute offset includes the
recorder's own latency (measured once by playing a click straight into the
sink: `--cal`), so the slope is the dependable number.

Configurations (each its own OpenDeck run):

  desktop      default stretcher (R3), device at 44.1 kHz, 44.1 kHz track
  r36          as the R36 launcher runs it: WSOLA, device at 48 kHz,
               48 kHz track
  r36-44k      WSOLA at 48 kHz playing a 44.1 kHz file (resampled on load)
  r36-1cpu     r36 squeezed onto one core (taskset), as a busy handheld
  bungee       the Bungee stretcher, 48 kHz
  skew         desktop, the master's clock 32 ppm off the tempo it sends

Loopback only: never on a network with real decks.  Linux; needs xvfb-run,
pactl and parec.  Exit status 0 = every configuration passed.
"""
import argparse, json, os, signal, subprocess, sys, tempfile, time, wave
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
ME, PLAYER = "127.0.0.1", 4
MASTER_TEMPO, CLICK_BPM = 126.0, 120.0
SINK = "oddrift"
SETTLE = 10.0          # seconds after SYNC before measuring (the phase loop pulls in)
LIMITS = dict(slope_ms_min=2.0, link_worst_beat=0.05, audio_spread_ms=10.0, audio_offset_ms=40.0)

CONFIGS = {
    "desktop":  dict(rate=44100, env={}),
    "r36":      dict(rate=48000, env={"OPENDECK_STRETCH": "wsola", "OPENDECK_SAMPLE_RATE": "48000"}),
    "r36-44k":  dict(rate=48000, track_rate=44100, env={"OPENDECK_STRETCH": "wsola", "OPENDECK_SAMPLE_RATE": "48000"}),
    "r36-1cpu": dict(rate=48000, cpus="0", env={"OPENDECK_STRETCH": "wsola", "OPENDECK_SAMPLE_RATE": "48000"}),
    "bungee":   dict(rate=48000, env={"OPENDECK_STRETCH": "bungee", "OPENDECK_SAMPLE_RATE": "48000"}),
    # A master whose clock is off its stated tempo, as two real devices'
    # crystals always are: it plays at 126.006 and Link carries 126.01
    # (two decimals), 32 ppm apart. Only SYNC's phase loop keeps up.
    "skew":     dict(rate=44100, master=126.006, env={}),
    # No SYNC: the R36 settings at a fixed +5 % (exactly the master's
    # tempo), so the speed never moves: whatever slides here is the
    # deck's accounting, not the phase loop.  Judged against its own beats.
    "r36-fixed": dict(rate=48000, sync=False, env={"OPENDECK_STRETCH": "wsola", "OPENDECK_SAMPLE_RATE": "48000"}),
    "fixed":    dict(rate=44100, sync=False, env={}),
    # Link heard as a tablet on Wi-Fi hears it: 20 ms late, up to 40 ms of
    # jitter, and in bursts on the ~102 ms beacon interval (its radio dozes
    # between beacons). OpenDeck on its own loopback address so the delay
    # applies (prodj::LinkNet). Run it long: --secs 600.
    "wifi":     dict(rate=44100, addr="127.0.0.11", env={"OPENDECK_LINK_LATENCY_MS": "20",
                     "OPENDECK_LINK_JITTER_MS": "40", "OPENDECK_LINK_BURST_MS": "102"}),
    "wifi-r36": dict(rate=48000, addr="127.0.0.11", env={"OPENDECK_STRETCH": "wsola", "OPENDECK_SAMPLE_RATE": "48000",
                     "OPENDECK_LINK_LATENCY_MS": "20", "OPENDECK_LINK_JITTER_MS": "40", "OPENDECK_LINK_BURST_MS": "102"}),
}


def click_track(path, rate, bpm=CLICK_BPM, secs=240):
    """A click on every beat from t=0: 4 ms of 2 kHz, the downbeat louder."""
    n = int(secs * rate)
    x = np.zeros(n, dtype=np.float32)
    k = np.arange(int(0.004 * rate))
    burst = np.sin(2 * np.pi * 2000 * k / rate) * np.exp(-k / (0.001 * rate))
    period = 60.0 / bpm * rate
    b = 0
    while int(round(b * period)) + len(k) < n:
        i = int(round(b * period))
        x[i:i + len(k)] += burst * (0.9 if b % 4 == 0 else 0.6)
        b += 1
    pcm = (np.clip(x, -1, 1) * 32767).astype("<i2")
    with wave.open(str(path), "wb") as w:
        w.setnchannels(2); w.setsampwidth(2); w.setframerate(rate)
        w.writeframes(np.repeat(pcm, 2).tobytes())


def onsets(path, t_start, rate):
    """Times (wall clock) of the clicks in a raw s16 mono recording."""
    x = np.fromfile(path, dtype="<i2").astype(np.float32) / 32768.0
    if not len(x):
        return np.array([])
    env = np.abs(x)
    thr = max(0.05, env.max() * 0.25)
    above = np.flatnonzero(env > thr)
    if not len(above):
        return np.array([])
    gap = int(0.1 * rate)            # one click per 100 ms at most
    starts = above[np.insert(np.diff(above) > gap, 0, True)]
    return t_start + starts / rate


def beat_err(times, phase):
    """Each time's distance from the master's nearest beat, in beats (−0.5..0.5)."""
    t0, beats, bpm = phase
    b = beats + (np.asarray(times) - t0) * bpm / 60.0
    return b - np.round(b)


def fit(t, err_beats, bpm):
    """Mean (beats), worst (beats), slope (ms per minute), spread round the line (ms)."""
    t, e = np.asarray(t), np.asarray(err_beats)
    # Unwrap across ±0.5 beat (a deck not synced can sit near half a beat off).
    e = np.unwrap(e * 2 * np.pi) / (2 * np.pi)
    e = e - np.round(np.median(e))
    ms = e * 60000.0 / bpm
    if len(t) < 4:
        return None
    a, c = np.polyfit(t - t[0], ms, 1)
    resid = ms - (a * (t - t[0]) + c)
    return dict(n=len(t), mean_beat=float(e.mean()), worst_beat=float(np.abs(e).max()),
                mean_ms=float(ms.mean()), slope_ms_min=float(a * 60.0), spread_ms=float(resid.std()))


class Drift:
    def __init__(self, a, work):
        self.a, self.work = a, work
        self.tracks = {}

    def track(self, rate):
        if rate not in self.tracks:
            p = self.work / f"click-{CLICK_BPM:g}-{rate}.wav"
            click_track(p, rate)
            self.tracks[rate] = p
        return self.tracks[rate]

    def calibrate(self, rate):
        """The recorder's latency: a click played straight into the sink."""
        rec = self.work / "cal.raw"
        p = self.track(rate)
        with open(rec, "wb") as out:
            r = subprocess.Popen(["parec", "-d", f"{SINK}.monitor", "--rate", str(rate), "--format=s16le",
                                  "--channels=1", "--latency-msec=5"], stdout=out)
            time.sleep(0.5)
            t_start = time.time() - 0.5          # parec's first sample, roughly; the cal removes the rest
            t_play = time.time()
            pl = subprocess.Popen(["paplay", "-d", SINK, "--latency-msec=5", str(p)])
            time.sleep(3.0)
            pl.kill(); r.kill(); r.wait(); pl.wait()
        on = onsets(rec, t_start, rate)
        if len(on) < 3:
            return 0.0
        period = 60.0 / CLICK_BPM
        return float(np.median((on - t_play) - np.round((on - t_play) / period) * period))

    def run(self, name, cfg):
        sys.path.insert(0, self.a.deckbench)
        from deckbench.testing import Bench
        rate = cfg["rate"]
        track = self.track(cfg.get("track_rate", rate))
        out = self.work / name
        out.mkdir(exist_ok=True)
        quit_at = self.a.secs + 20
        sync = cfg.get("sync", True)
        script = f"4:play; 6:{'sync' if sync else 'tempo=5'}; {quit_at}:quit"
        series = []                      # (t, link err beats)
        with Bench(numbers=[2, 3], on=True, init={2: "play,master", 3: "play,sync"}, shift=0) as bench:
            master = cfg.get("master", MASTER_TEMPO)
            bench.post(f"api/deck/2/tempo/{master}")
            env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}
            env.update(XDG_DATA_HOME=str(out / "xdg"), XDG_CONFIG_HOME=str(out / "xdg"), OPENDECK_LINK_IFACE="lo",
                       OPENDECK_STEMS="0", OPENDECK_AUTOPLAY="0", OPENDECK_SCRIPT=script,
                       PULSE_SINK=SINK, PIPEWIRE_NODE=SINK, RUST_LOG="info,wgpu=off,naga=off", **cfg["env"])
            if cfg.get("addr"):
                env["OPENDECK_LINK_ADDR"] = cfg["addr"]
            self.me = cfg.get("addr", ME)
            cmd = ["xvfb-run", "-a", "-s", "-screen 0 1700x1000x24", self.a.opendeck,
                   "--player", str(PLAYER), "--link-send", str(track)]
            if cfg.get("cpus"):
                cmd = ["taskset", "-c", cfg["cpus"]] + cmd
            log = open(out / "opendeck.log", "w")
            rec_path = out / "audio.raw"
            rec_out = open(rec_path, "wb")
            rec = subprocess.Popen(["parec", "-d", f"{SINK}.monitor", "--rate", str(rate), "--format=s16le",
                                    "--channels=1", "--latency-msec=5"], stdout=rec_out)
            time.sleep(0.5)
            t_rec = time.time() - 0.5
            od = subprocess.Popen(cmd, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
            synced_at, master_phases = None, []
            deadline = time.time() + quit_at + 30
            try:
                while od.poll() is None and time.time() < deadline:
                    s = bench.state()
                    me = self.device(s)
                    mp = (s["decks"]["2"] or {}).get("phase")
                    if mp:      # the bench rounds its own tempo to 0.01: the true one
                        mp = [mp[0], mp[1], master]
                    if mp:
                        master_phases.append(mp)
                    if me and ((me.get("status") or {}).get("sync") or not sync) and me.get("phase") and mp \
                            and abs(me["phase"][2] - mp[2]) < 0.05:
                        if synced_at is None:
                            synced_at = time.time()
                        t = max(me["phase"][0], mp[0])
                        ours = me["phase"][1] + (t - me["phase"][0]) * me["phase"][2] / 60.0
                        theirs = mp[1] + (t - mp[0]) * mp[2] / 60.0
                        d = ours - theirs
                        series.append((t, d - round(d), me["phase"][2]))
                    if synced_at and time.time() - synced_at > SETTLE + self.a.secs:
                        break
                    time.sleep(0.25)
            finally:
                try:
                    os.killpg(od.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                od.wait()
                rec.kill(); rec.wait(); rec_out.close()
        return self.judge(name, series, synced_at, master_phases, rec_path, t_rec, rate, out)

    def device(self, state):
        for d in state.get("protocols", {}).get("prolink", {}).get("devices", []):
            if d.get("number") == PLAYER and d.get("ip") == getattr(self, "me", ME):
                return d
        return None

    def judge(self, name, series, synced_at, master_phases, rec_path, t_rec, rate, out):
        if not synced_at or not master_phases:
            return name, False, "OpenDeck never synced (see opendeck.log)", {}
        from_t = synced_at + SETTLE
        link = [(t, e) for t, e, _ in series if t >= from_t]
        lf = fit([t for t, _ in link], [e for _, e in link], MASTER_TEMPO) if link else None
        # The master plays at a steady tempo from one anchor: its last phase holds for the whole run.
        mp = master_phases[-1]
        on = onsets(rec_path, t_rec - self.cal, rate)
        on = on[on >= from_t]
        af = fit(on, beat_err(on, mp), MASTER_TEMPO) if len(on) else None
        res = {"link": lf, "audio": af, "cal_ms": self.cal * 1000}
        json.dump(res, open(out / "result.json", "w"), indent=1)
        np.savetxt(out / "link.tsv", np.array(link) if link else np.zeros((0, 2)), fmt="%.4f", header="t err_beats")
        if not lf or not af:
            return name, False, f"too little to measure: link {len(link)} points, audio {len(on)} clicks", res
        why = []
        if abs(lf["slope_ms_min"]) > LIMITS["slope_ms_min"]:
            why.append(f"link drifts {lf['slope_ms_min']:+.1f} ms/min")
        if lf["worst_beat"] > LIMITS["link_worst_beat"]:
            why.append(f"link worst {lf['worst_beat']:.3f} beat")
        if abs(af["slope_ms_min"]) > LIMITS["slope_ms_min"]:
            why.append(f"audio drifts {af['slope_ms_min']:+.1f} ms/min")
        if af["spread_ms"] > LIMITS["audio_spread_ms"]:
            why.append(f"audio wobbles ±{af['spread_ms']:.1f} ms")
        if abs(af["mean_ms"]) > LIMITS["audio_offset_ms"]:
            why.append(f"audio {af['mean_ms']:+.0f} ms off the master's beat")
        own = af["slope_ms_min"] - lf["slope_ms_min"]
        if abs(own) > LIMITS["slope_ms_min"]:
            why.append(f"audio slides {own:+.1f} ms/min off its own Link beats")
        detail = (f"audio vs own beats {own:+.2f} ms/min; link {lf['mean_beat']:+.3f} beat (worst {lf['worst_beat']:.3f}), {lf['slope_ms_min']:+.2f} ms/min; "
                  f"audio {af['mean_ms']:+.1f} ms ±{af['spread_ms']:.1f}, {af['slope_ms_min']:+.2f} ms/min ({af['n']} clicks)")
        return name, not why, detail + ("" if not why else "  ← " + "; ".join(why)), res


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--opendeck", default=str(ROOT / "target/release/opendeck"))
    ap.add_argument("--deckbench", default=os.path.expanduser("~/sandbox/thirdparty/deckbench"))
    ap.add_argument("--secs", type=float, default=90.0, help="how long to measure after SYNC settles")
    ap.add_argument("--only", type=lambda v: v.split(","), help=f"configurations: {','.join(CONFIGS)}")
    ap.add_argument("--keep", help="keep recordings, logs and results here")
    a = ap.parse_args()
    for p, what in ((a.opendeck, "OpenDeck (cargo build --release -p opendeck-app)"), (a.deckbench, "Deckbench")):
        if not os.path.exists(p):
            sys.exit(f"no {what} at {p}")
    work = Path(a.keep or tempfile.mkdtemp(prefix="deckbench-drift-")).resolve()
    work.mkdir(parents=True, exist_ok=True)
    names = a.only or list(CONFIGS)
    mod = subprocess.run(["pactl", "load-module", "module-null-sink", f"sink_name={SINK}", "rate=48000"],
                         capture_output=True, text=True, check=True).stdout.strip()
    results = []
    try:
        d = Drift(a, work)
        d.cal = d.calibrate(48000)
        print(f"recorder latency {d.cal * 1000:.1f} ms (taken off the audio times)", flush=True)
        for n in names:
            name, ok, detail, _ = d.run(n, CONFIGS[n])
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
