# Latency compensation: lining up with the master by ear

Status: plan (2026-12-17). Built: the by-ear trim, MENU → OUTPUT LATENCY
(2026-12-18; per output device, live). Not built: reading the system, the
master-model table, calibration.  Background and measurements:
[bugfixes/handheld-sync-sawtooth.md](../bugfixes/handheld-sync-sawtooth.md).

## The problem

With the SYNC sawtooth fixed, a following deck holds a *constant* offset
from the master, but the constant depends on the setup: the TrimUI Brick
(built-in output) sounds 9.5 ms after an XDJ-1000MK2, the desktop through
a MAYA44 USB 21.6 ms after it.  Both held within ~2 ms for minutes, so the
error is not noise; it is latency nobody accounted for.

A number typed in per setup (`OPENDECK_OUTPUT_LATENCY_MS`, the only knob
today) cannot be the answer: it changes with the output device, the
buffer size, the sound server and the master's model.  The deck has to
work most of it out from the system, the way a DAW does.

## The four parts

| Part | What it is | Source |
|---|---|---|
| 1. Card buffering | samples written but not yet played | **read live** from the output callback's timestamps (done) |
| 2. Hidden output delay | USB transport, the card's converters, sound-server buffering | **read from the system** where it reports it; else calibrated once per device |
| 3. Network | master's packet to our socket | **measured live**: < 1 ms on a cable, Wi-Fi varies |
| 4. Master's beat-to-sound | when a player sends its beat packet relative to its own sound | **not readable**: a table keyed by the model the player announces, measured on the bench |

The two measurements already split them: both decks followed the same
XDJ, so part 4 is common, and the 12 ms between them is the desktop's own
output (part 2) that the system should be able to report.

## How DAWs do it (and where we differ)

- **Read the driver.**  ASIO `GetLatencies`, CoreAudio device + stream
  latency + safety offset, JACK/PipeWire port latency.  The DAW adds them
  up and shifts audio.  OpenDeck today reads only part 1 (through cpal).
- **A per-interface correction for drivers that under-report.**
  Ableton's Driver Error Compensation, Reaper's manual offset, Logic's
  Recording Delay, usually set once by a loopback recording.
- **Ableton Link** defines the shared beat *at the speaker*; every peer
  subtracts its own output latency.  This is what we want SYNC to mean.
- **Pro DJ Link makes no such promise.**  A player sends its beat packet
  whenever its firmware does, relative to its sound.  Pioneer can hard-code
  that across its own players; we need part 4 per model.

## Plan

1. **Measure what each platform reports** against the bench's measured
   offset.  Linux first: `snd_pcm_delay`, `snd_pcm_status` audio timestamps
   (link-estimated/absolute where the driver supports them), PipeWire node
   latency, next to what cpal hands us.  Desktop + MAYA (loop cable), then
   the Brick, R36, Pi.
2. **Use what closes the gap**, per backend: ALSA status timestamps /
   PipeWire latency on Linux; CoreAudio device + stream latency + safety
   offset on macOS; `AVAudioSession.outputLatency` on iOS; AAudio
   `getTimestamp` presentation time on Android; WASAPI stream latency on
   Windows.
3. **Part 4 table**, keyed by the model name in the master's keepalive.
   XDJ-1000MK2 measured first (the click bench); CDJ-3000, CDJ-2000NXS2,
   OpenDeck-as-master next.  Unknown models get 0.
4. **Calibration for what is left**, stored per output device (name +
   rate + buffer):
   - with a mic (phone, iPad, laptop): play clicks, hear them, store the
     round trip minus the input side;
   - with a line in or mic hearing the master: line up its beat packets
     with its sound (measures part 4 for that unit, and can keep doing so);
   - by ear in a MENU (nudge until the two clicks fuse) as the last resort.
5. **Show it**: a LATENCY readout (parts 1-4 and the total) in MENU, and in
   the debug log once a second while synced.

Acceptance: the click bench reads within ±2 ms of zero offset on every
platform in the soak list ([TODO.md](../TODO.md#sync-latency-and-soak)),
with no hand-set numbers.
