# SYNC on the beat by Link, off it by ear

**Status:** four causes found and three fixed (2026-12-11/12): `0c2600e`
(output latency, in part), `9d66c0d` (WSOLA splices, SYNC's phase loop),
and the commit carrying this write-up (the analysed tempo). One left open:
the latency PipeWire does not report.
**Affected:** every platform, since the start; the R36 handhelds (WSOLA,
48 kHz) the worst.
**Reported by:** users, via Dan: "sync isn't working on these devices and
timing is drifting".

Part of the whole SYNC story: [sync-stability.md](sync-stability.md).

---

## Why nothing caught it

Every Link test so far timed **packets**: the beats OpenDeck sends, as
Deckbench, beat-link or a real XDJ sees them (`suite.py`'s `sync` looks
once, 7 s after SYNC). Those were always right, within 0.01 beat. A deck
can send every beat on time and still be heard off the beat, because the
beats come from OpenDeck's *estimate* of what is playing (decoder position
less what is queued, on the track's beat grid), never from the sound.

## The test that hears it: `tools/deckbench/drift.py`

`make link-drift-suite`. A Deckbench CDJ is tempo master at 126 BPM.
OpenDeck, SYNC on, plays a generated 120 BPM click track (the stretcher at
+5 %) into a null sink, recorded with `parec`; the recorder's own latency is
measured first by playing a click straight into the sink. For 90 s after
SYNC settles it fits, against the master's beat timeline:

- **link**: the phase of the beats OpenDeck sends (what a CDJ syncs to);
- **audio**: when each click is actually heard;
- **audio vs own beats**: the two slopes' difference, which isolates the
  deck's accounting from SYNC.

Configurations: `desktop` (Rubber Band R3, 44.1 kHz); `r36` as the launcher
runs it (WSOLA, device and track at 48 kHz); `r36-44k`, `r36-1cpu`,
`bungee`; `skew` (the master's clock 32 ppm off the tempo it sends, as two
real devices' always are); `fixed` / `r36-fixed` (SYNC off, pitch at
exactly +5 %, so nothing moves the speed). Limits: drift under 2 ms/min,
Link error under 0.05 beat, audio wobble under ±10 ms, offset under 40 ms.

## What it found, in the order found

### 1. The output's own latency was never counted (all platforms)

First run: every configuration's Link beats within 0.01 beat of the
master's, its clicks **75–79 ms late**. The heard position counted the
ring buffer and the stretcher, never what the device and sound server hold
after the ring. No commit ever read the device's timestamps; this dates
from the heard-position estimate itself (`ea6dd13`).

Fix (`0c2600e`): the cpal callback reports when its buffer will be heard
(`OutputCallbackInfo::timestamp`, playback − callback, plus half a buffer:
`device_latency_frames`) into `AudioStats::out_latency_frames`; the
processor counts it in `in_flight`, so the heard position, SYNC's phase,
the beats sent and the playhead all move with it.
`OPENDECK_OUTPUT_LATENCY_MS` adds what a device hides.

**Open:** through PipeWire's ALSA plugin cpal sees 13 ms of ~84; its delay
figure leaves out PipeWire's own buffering. The desktop still measures
~55–75 ms late. Reading the real figure needs PipeWire's own API (or JACK).
Unmeasured: macOS, iOS, Android, Windows, and the R36's own ALSA device.

### 2. WSOLA spliced 0–15 ms after where the deck thought (R36)

`r36`: audio **−6.2 ms/min** with Link exact. The recording, as error
against a perfect grid:

```
 7.8 s  +5.03 ms     a steady creep ...
30.7 s  +5.74 ms
34.5 s  +0.53 ms     ... and a snap back
42.1 s  -1.16 ms
```

WSOLA builds its output from 40 ms chunks, each started wherever in a
15 ms window best continues the last, but the input cursor advances by the
nominal amount whatever was chosen. So what is heard sits 0–15 ms from the
deck's accounting, and on steady material the choice crept across the
window and wrapped. Nothing on Link sees it.

Fix (`9d66c0d`): after the first chunk (still at offset 0, so a CUE hits
its transient) the cursor sits half a window early, so the window is the
nominal position ± 7.5 ms; the target is the chunk's *middle* (it plays at
1×, so its centre, (seq + ovl)/2 in, belongs on the nominal timeline); the
score is fully normalised less a small cost for distance from the target,
so silence and near-ties land exactly. Measured: **+0.7 ms/min, ±0.5 ms**.

Inherent, and left: inside one chunk WSOLA plays at 1×, so a click near a
chunk's end is off by up to half a chunk × the tempo change (±0.8 ms at
+5 %), never accumulating; under a continuous signal the search moves a
splice up to ±4 ms to keep the waveform whole (jitter round the beat, mean
zero); and at large ratios compressing time throws input away, so a very
short transient can be lost (3 clicks in 100 at +16 %; needs
transient-aware splicing).

Unit test: `clicks_land_where_the_deck_says_they_do` (the old code fails
it with the same sawtooth).

### 3. SYNC rode a dead band (all platforms, real devices)

`skew`: **−1.56 ms/min**. SYNC corrected phase only past 0.01 beat (5 ms at
126), so a steady clock difference let the phase slide to that edge and
get knocked back. Two crystals always differ by tens of ppm, and Link
carries tempo to 0.01 BPM, so on real hardware this always happens; on one
machine everything shares a clock, which is why it needed `skew` to show.

Fix (`9d66c0d`): a PI loop on every master beat (Kp 0.3, Ki 0.03; 0.5 for
errors over 0.03 beat so a fresh SYNC still pulls in fast), no dead band;
the integral is a standing speed trim (±0.2 %) that learns the clock
difference. Measured: **−0.08 ms/min**, Link 0.00. Unit test
`a_skewed_master_clock_is_learned_not_chased`: 32, −50 and 300 ppm settle
to 0.00 ms; ±1 ms of beat jitter stays within 1 ms (an integral-only loop
inside a 1e-4 band circled instead of settling; the proportional step runs
down to zero error).

### 4. The analysed tempo was 10–17 ppm off (any analysed track)

After 2 and 3, `r36` still slid **+0.96 ms/min**, both halves of the run
alike, while the desktop sat at −0.08. With SYNC off (`r36-fixed`) the
audio held the master exactly (+0.01 ms/min) and the **Link beats** drifted
+0.69 ms/min: the sound was right, the beats were wrong. Bungee at 48 kHz
showed the same split, so not WSOLA. The beats come from the beat grid:

```
click-120-48000.wav: 120.001337 BPM     (11 ppm fast: 0.67 ms/min)
click-120-44100.wav: 120.000015 BPM
```

`fit_grid` searched ±0.4 BPM in 0.01 steps then ±0.01 in 0.001 (8 ppm at
120), stepping from MiniBPM's estimate by repeated addition, so it never
landed on the true tempo and which files came out close was luck (a 120 BPM
kick loop at 44.1 kHz: −16.7 ppm). SYNC aligns the grid to the master, so a
grid 11 ppm fast slides the heard beat 0.67 ms a minute.

Fix (this commit): after the search, every beat's onset peak is found to a
fraction of a hop (a parabola through the peak) and a weighted straight
line fitted through them (weak beats left out, then any over a hop off),
twice. Unit test `the_tempo_is_exact_to_a_few_ppm` (round and fractional
tempos, 44.1 and 48 kHz, with hats): all within 3.05 ppm, most under 1. The
click files: 120.000131 (48 kHz) and 119.999742 (44.1 kHz). Tracks with a
rekordbox grid (from the stick) were never affected.

## Before and after (90 s each, audio drift vs the master)

| Run | Start | After 1 | After 2+3 | After 4 |
|---|---|---|---|---|
| `r36` (WSOLA, 48 kHz) | −6.2 ms/min, ±5 ms sawtooth | — | +0.96 | **+0.02** |
| `r36-fixed`: audio vs its own beats | — | — | −0.68 | **−0.02** |
| `skew` (32 ppm) | −1.56 (old loop) | — | **−0.08** | — |
| `desktop` (R3, 44.1 kHz) | +0.04 … +3.77 | — | −0.08 | **−0.58, +0.22** (two runs) |

The desktop's runs scatter about ±0.6 ms/min with the sign flipping
between runs: noise at this length, not drift (two minutes of it is about a
millisecond). Constant offset by ear through PipeWire: 75–79 ms at the
start, 46–55 ms now (finding 1, open).

## Left open

- PipeWire's unreported latency (finding 1); and every platform but this
  desktop unmeasured for it.
- WSOLA's lost transients at large tempo changes (finding 2).
- Bungee measured ~20 ms later than the other engines: its latency
  accounting, to check.
- The first grid line sits ~5 ms before a click's attack: the deliberate
  `REKORDBOX_LEAD_MS` (6 ms), matching rekordbox's grids, not a fault.
