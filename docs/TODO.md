# TODO

Dan's open list, newest first.  Topic lists: [TODO-cdj-3000.md](TODO-cdj-3000.md),
[TODO-analysis.md](TODO-analysis.md); ideas not yet work:
[design/product-ideas.md](design/product-ideas.md).

## SYNC latency and soak

Background: [bugfixes/handheld-sync-sawtooth.md](bugfixes/handheld-sync-sawtooth.md).

- **Latency compensation read from the system, not a typed offset**
  (Dan, 2026-12-17).  Plan: [design/latency-compensation.md](design/latency-compensation.md).
  Today a follower holds a constant offset that depends on the setup
  (Brick +9.5 ms, desktop + MAYA +21.6 ms behind an XDJ-1000MK2).
  1. Log what each platform reports (ALSA delay / status timestamps,
     PipeWire latency, cpal) next to the measured offset.
  2. Use it per backend (ALSA, PipeWire, CoreAudio, iOS, AAudio, WASAPI).
  3. Master beat-to-sound table by model (XDJ-1000MK2 first).
  4. Calibration per output device: mic round trip, hearing the master,
     by ear in MENU as the last resort.
  5. LATENCY readout in MENU (the by-ear trim, MENU → OUTPUT LATENCY, is
     built: 2026-12-18).
- **Confirm the desktop's late-Wi-Fi-beat fix by recording** (4117616):
  the deck log went 35 -> 0 false beats; one 5-minute click run with
  "SYNC Test 128" on the XDJ is still owed.
- **Full benchmark soak, every platform** (Dan, 2026-12-17).  A
  repeatable run per platform before each release, results in
  `docs/BENCHMARKS.md`:
  - *Platforms*: Linux desktop (PipeWire and plain ALSA), macOS, Windows,
    iPad, iPhone, Android, Pi 5, Pi 4, Pi Zero W, R36, TrimUI Brick, web,
    Overdeck plugin.
  - *Masters*: XDJ-1000MK2, CDJ-3000 (unit or emulator), another
    OpenDeck; and OpenDeck as master with the XDJ following.
  - *Networks*: cable, Wi-Fi, a machine on both (the duplicate-beat case).
  - *Length*: 1 hour per run (sync_track.py `--mins 60`), plus a 4-hour
    run on the handhelds on battery.
  - *Scenarios inside a run*: steady; pitch moves (±2, ±6 %, ramps);
    master handoff; track load mid-run; KEY LOCK on/off; each stretch
    engine (R3, R2, Bungee, WSOLA) where the platform offers it; screen
    off / backgrounded on phones.
  - *Measured*: offset median and spread (two_deck_clicks.py), drift per
    minute, worst beat, false beats and underruns from the deck log, CPU,
    temperature and throttling, memory growth, battery drain.
  - *Pass*: within ±2 ms of the setup's offset (±2 ms of zero once
    compensation lands), no drift, no underruns, no memory growth.
  - *Tooling*: one script that starts the recording, the deck and the
    script for the run, then writes a results row; a long-run mode for
    two_deck_clicks.py (per-minute summary, events marked).
- **Queued from the sawtooth bench**: XDJ-1000MK2 cannot browse OpenDeck
  (needs `export.pdb` + ANLZ); a cut-off WAV loads with a nonsense tempo
  (should load its real length); a bare click track reads at 2:3 tempo;
  TrimUI's misleading dmix warning; a silent device at startup counted as
  underruns.

## DVS

- **Key lock with the record (optional, #92).**  The record plays the
  track varispeed (pitch follows the platter); Rubber Band is bypassed
  while it has the deck.  That is the rekordbox DVS / Serato default and
  stays the default.  Later: with MASTER TEMPO on, keep the key while the
  record turns steadily, and drop straight to varispeed the moment a hand
  moves the platter (no stretcher delay under a scratch), handing over
  without a jump or click.  Design and tests in the issue.
- iPad test on TestFlight (PCM2902), then the App Store submission.
- P4: port the steady-pitch fixes (bbe097e: smoothed held speed, gliding
  ABS bend) to `src/vinyl_rules.h`.

## iOS

- **iPad app silent with the ring/silent switch on: fixed in 0.3.28.**  The
  cause: no audio-session category, so iOS used SoloAmbient and the switch
  muted the app (explained by the developer who fixed it; PR #50, the
  Playback category in `ios/freedj/main.m`).  0.3.10 (live until 0.3.28,
  2026-11-16) did not have it, so reports from 0.3.10 users fit.  If a
  report comes from 0.3.28 or later, ask for the version and
  `opendeck-log.txt`, and look at the hardening below.
- ~~Hardening~~ done (#78): every platform's output is kept alive by
  `audio_cpal::keep_alive` (rebuilt on an error, on callbacks stopping, and
  on iOS route changes / media-services reset / interruption end); session
  errors and route changes go to `opendeck-log.txt`.  Unit-tested with a
  fake stream; not yet tried on a device (headphones out, AirPlay on).
- **CDJ-3000 skin on iPhone.**  The phone keeps the XDJ pages (the skin
  is not offered on a phone: `settings.phone`).  Needs a phone layout for
  the CDJ-3000 screen (the two-page SCREEN / CONTROLS model, 932 x 430
  points), the top-row keys from the Pi panel layout (`cdjface::top_layout`)
  are a starting point.
- 0.3.32 in review (submitted 2026-11-18, manual release).

## Pi deck (appliance)

- **Jog (DJ2Go) in VINYL: waveform moves, no sound** (Dan, 2026-11-18).
  Not reproduced: tests show a turn heard both paused and playing at a
  hand-turned rate (`a_jog_turn_while_paused_scrubs_with_sound`).  It was
  reported on the build with the dropout bug (ring starved every 200 ms,
  fixed bc6a482), which would chop a scrub's small bursts to near silence.
  Retest on the current build; if still muted, capture the log with
  `RUST_LOG=opendeck_app=debug`.
- Speed knob (VINYL SPEED ADJUST, touch / release): not built, see
  TODO-cdj-3000.md.

- **Black gap between the splash and the deck** (a few seconds while the
  deck starts): measure on the Pi, then close it (keep the splash up until
  the first frame, or draw the deck sooner).
- **Power**: the test Pi's supply offers 3 A and logged an undervoltage at
  boot; use the official 27 W.  Consider taking the stems overclock off
  (`/boot/firmware/config.txt`, `arm_freq=2800`) for the appliance.
- HDMI plugged in at boot extends the deck over both screens (not a
  mirror); a real mirror needs the deck to re-layout when outputs change.
- Text and the rotary under the fill squeeze/stretch (SDL path) still
  imperfect; see `design/display-fitting.md`.

## Browsing

- **The deck's own music browsed like a stick**: ARTIST, ALBUM, TRACK, KEY,
  HISTORY, FOLDER with PREVIEW / BPM / KEY from OpenDeck's own analysis
  (background analysis for tracks not yet analysed).  Proposed 2026-11-18,
  not started.
- FOLDER rows, PREVIEW cells and cue marks in list previews: check against
  the CDJ-3000 emulator and match.

## Link / CDJ-3000

- **OpenDeck as master does not appear in other players' WAVEFORM view**:
  CDJs never fetch our analysis; likely needs a rekordbox export
  (`export.pdb` + ANLZ) of our own library.  Findings:
  `reference/cdj-3000-master-and-waveform-view.md`.
- Which playing player a CDJ-3000 hands MASTER to when several play (we
  pick the lowest number).
- PR #54 (waveform view, INFO tabs, MASTER): rebased and updated to the
  unit's behaviour 2026-11-18; review and merge.

## Testing

- **Run the test suite per platform on tagged releases** (Dan, 2026-11-18):
  today only Linux runs it on every push, Windows on `win-v*` tags; the
  macOS, iOS and Android workflows only build.  Add `cargo test` to the
  macOS release workflow, and the suite on the iOS simulator / an Android
  emulator at `ios-v*` / `android-v*` tags (their `cfg(target_os)` paths
  differ: the iOS output is never rebuilt, Linux's is).
- Heard-position estimate ignores a loop's wrap: for the time the ring holds
  (~70 ms at 1x) after a wrap it reads just before the loop's start.

- **UI regression tests per platform**: render each platform's screen
  headless (iPad faceplate, iPhone pages, desktop, Pi 800 x 480, XDJ) with
  a fixed track and compare with reference images in CI.
