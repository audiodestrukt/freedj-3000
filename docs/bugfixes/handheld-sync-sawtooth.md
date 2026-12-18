# SYNC "sawtooth" on a handheld following an XDJ over Pro DJ Link

**Status (2026-12-16/17):** the sawtooth is gone on the TrimUI Brick. Nine
causes found, each fixed with a test; measured on the real decks with a
click track, by recording both decks' sound. What is left is a fixed offset
per setup (the Brick +9.5 ms, the desktop into a MAYA44 +21.6 ms behind the
XDJ), which needs latency compensation per output device and master model
(below). Since 2026-12-18 it can be set by ear, MENU → OUTPUT LATENCY
(`f852353`); reading it from the system is planned.
**Affected:** every deck following a master over Link; most of all a
handheld on Wi-Fi with a slow output thread (the Brick). Several of the
causes are in the engine and affected every platform.
**Reported by:** Dan, testing an XDJ-1000MK2 (factory firmware) as master
and the Brick (OpenDeck, SYNC) on Wi-Fi: the synced deck "drifts in between
corrections", a sawtooth.

Part of the whole SYNC story: [sync-stability.md](sync-stability.md).

---

## What was heard

Against an XDJ the Brick slid off the beat, then snapped back, again and
again. The deck's own per-beat phase log (`RUST_LOG=info,opendeck_app::prodj=debug`,
"ProDJ sync: beat phase") showed it: on Bass Face, between dropouts the
median error was 2.3 ms, but every 20-60 s the deck fell 16-19 ms behind
and took 4-7 beats to come back; a later run had single beats 37 and 88 ms
off.

## The bench

Everything below was measured on real hardware, not only in tests:

- **Decks:** XDJ-1000MK2, factory firmware 1.45, wired, MASTER, SYNC off.
  TrimUI Brick (A133P, 4 × Cortex-A53, 1 GB), OpenDeck, R3 short, SYNC on,
  Wi-Fi. Later the desktop (i9, ALSA) as a second follower, wired.
- **Sound:** both decks' outputs into a MAYA44 USB (Brick headphones → in
  1/2, XDJ line out → in 3/4; for the desktop, MAYA out 1 → in 1 by a patch
  cable). Both into one interface, so whatever the interface adds is the
  same for both and drops out of the comparison.
- **Track:** `tools/deckbench/sync_track.py`: 10 minutes at exactly 128 BPM,
  a kick on every beat (so analysis finds the grid), a 3 ms 2 kHz click on
  every beat for timing, peaks at −13 dBFS (the XDJ's fixed line out clips
  the MAYA with a mastered track). Real tracks ran out before a run said
  anything.
- **Getting the track onto the XDJ:** the XDJ could not browse the Brick
  over LINK (below), and does not play FLAC. The WAV was imported into
  rekordbox 7.2.19 under Wine on the desktop, analysed (128.00), and
  exported to the XDJ's stick. Factory firmware sends **no beat packets**
  for a track without rekordbox analysis: it plays, but cannot be master.
- **Analysis:** `tools/deckbench/two_deck_clicks.py`: every master click in
  the 1.2-4 kHz band (kick filtered out), the follower's located by
  matching the master's click waveform near it. A half-peak threshold timed
  1 beat in 7 a whole stretcher block late on a click smeared by full R3;
  waveform matching does not. It also prints each deck's own beat-to-beat
  intervals, which says *which* deck moved.
- **Also:** `tools/deckbench/remote_deck.py` (one deck's clicks against the
  master's beat packets), `crates/app/examples/alsa_wakes.rs` (how an
  output's callbacks arrive), `tools/deckbench/link_copies.py` (which
  interfaces each beat packet arrives on, and how late),
  `crates/app/examples/rt_budget.rs` (stretcher CPU per engine).

## The causes, in the order found

### 1. Wi-Fi power save (TrimUI launcher)

The Brick's radio dozed between the access point's beacons: 200 pings,
power save on: median 36 ms, p90 195, max 327; off: median 3.9, p90 10.8.
Every beat packet waited for the next beacon. **Fix:** the launcher turns
power save off while the deck runs, says it again every 30 s (a reconnect
turns it back on), and puts it back after (`OPENDECK_WIFI_POWERSAVE=keep`
leaves it). Tested in `tools/ci/test-trimui-launch.sh`, run by CI.

### 2. The Brick went to sleep mid-set (TrimUI launcher)

TrimUI's `keymon` suspends after `dimtime` (300 s) without a button press;
a set run on SYNC presses none, and the deck woke with its audio streams
failed (`POLLERR`) and Wi-Fi gone, sometimes at a new address. keymon skips
this while `/tmp/stay_awake` exists: the launcher holds it while the deck
runs. Same CI test.

### 3. The master-beat filter started over on every tempo change (engine)

SYNC times the master's beats by the earliest arrivals over 64 beats
(packets are only ever late). It reset whenever the master's tempo moved
more than 0.05 %, which a pitch ride or a DVS master does nearly every
beat. Beats are now placed on the master's own timeline (the running sum of
its beat lengths) and only a step over 4 % starts over. Through the Wi-Fi
test model with a master wobbling ±0.4 %: from ~80 ms late wandering 130 ms
to ~27 ms late wandering 11. Test:
`a_wobbling_master_over_wifi_keeps_its_clean_beats`.

### 4. A stretcher the Brick can run (engine)

Full R3 costs 1.26 of a Brick core per deck at +8 %: not real time. R3 with
its short window costs 0.36, R2 0.38, Bungee 0.11, WSOLA 0.012
(`rt_budget`). Beat placement through the deck at +5 %: R3 and R3 short
within 0.3-0.5 ms, Bungee 0-0.1, WSOLA ±0.7 (a slow sawtooth of its own),
R2 up to ~10 ms off. `OPENDECK_STRETCH=r3-short` and `r2` added; the TrimUI
launcher uses R3 short.

### 5. The ring ran dry when the output asked for a whole buffer (engine)

Woken late, the Brick's dmix asked for 4 064 frames (85 ms) at once, more
than the 8 192-sample ring had ready: an underrun, and SYNC 16-19 ms behind
for 4-7 beats — the sawtooth as first heard. The Pi's old bug
(`pi-usb-audio-dropouts.md`), the same cure, now for every platform: the
ring has 300 ms of room and fills to twice the largest request, so an
output asking for small chunks queues exactly as before. Test: a stand-in
device taking 4 064 frames every 85 ms (36 underruns in 3 s before, none
now). Commit `08ce1f6`.

### 6. Why the Brick's output thread woke late (TrimUI launcher)

Not load, heat, RT throttling, CPU hotplug or memory. TrimUI's system dmix
(`/etc/asound.conf`: the codec in 2 048-frame periods, 8 192 buffer) lets
its client sleep through one period every ~10 s whatever the stream asks
for. `alsa_wakes`, silence, the deck not running, 90-120 s each:

| stream buffer | wakes with < 5 ms left | lead normally |
|---|---|---|
| cpal default (4 096 here) | 2.7-3.3 a minute | 42.7 ms |
| 4 096 | 6.7 a minute | 42.7 ms |
| **6 144** | **0** | 85.3 ms |
| 8 192 | 0 | 128 ms |

The miss happens with every buffer; only the margin changes. The launcher
asks for 6 144 frames on the built-in output (`OPENDECK_AUDIO_PERIOD`): a
missed wake leaves 42 ms instead of 0.7, for ~43 ms more from PLAY to
sound. SYNC is not moved by it (it counts the card). Commit `103bdf4`.

### 7. A late output thread moved the heard position (engine)

The deck counted what the card holds as one figure per callback: its lead
plus half a buffer. While the output thread was late nothing left the ring,
so the playhead stood still while the sound went on, then jumped by what it
had missed; and the late callback's short lead read as the card holding
21 ms less (the "64 ↔ 43 ms" in the Brick's log). SYNC heard both as the
deck slipping. Now the output says when the ring's next frame is heard and
`audio::InFlight` counts the card's share down at real time; Link's
estimate takes it exactly when the output reports a time. Also the
position is published beside what is queued, not before the stretch (a
read in between was a block, 10.7 ms, ahead, ~1 % of reads). Test
`a_late_output_thread_does_not_move_the_heard_position` (a Brick-like
dmix stand-in, every fifth wake late, a click track): 13 ms off typically
and 64 at worst before; 0.02 ms typically and ~1 ms worst after, Link's
estimate within 0.1 ms. Commit `fabce7f`.

### 8. PLAY from a cue started from nothing (engine)

CUE resets the stretcher and empties the ring; nothing was made again
until PLAY, so the first buffers came from a standing start: on the Brick a
burst of underruns and a synced deck ~80 ms off at the start. A paused deck
now primes the ring with the cue's sound (publishing nothing, so the
playhead, paused jog and waveform drag still read the cue), parks once
primed, and primes again if tempo, key lock or KEY SHIFT change while cued.
Test `play_from_a_cue_is_heard_on_the_first_buffer`. Commit `3192c79`.

### 9. A late copy of the master's beat taken as a new beat (engine)

Found on the desktop, not the Brick. The desktop is on the network three
times (eno1, a USB Ethernet adapter, Wi-Fi), so each broadcast arrives three
times (`link_copies.py`): the cable copies within 0.1 ms, the Wi-Fi copy
30 ms late typically and up to 113 ms. Copies were dropped only inside
100 ms; past it, one was taken as a beat a quarter of a beat early, SYNC
nudged −3 % for a beat, and the deck's clicks came ~10.7 ms late for 3-4
beats, about every 6 s. The recording showed it as runs of late beats,
the follower's own intervals jumping +10-11 ms then −3.5 ms × 3 (the XDJ's
perfectly even), and the deck's log as an extra "beat phase" reading
~105 ms after a real one, reading ~+0.23 beat. A copy is now the same
player and beat-in-bar within ¾ of a beat (or anything inside 100 ms); a
one-beat loop's beats still all count. Test
`a_late_wifi_copy_of_the_masters_beat_is_not_a_new_beat`. Deck log before
/ after: extra readings between beats 35 → 0, readings over 7 ms 134 → 14.
Commit `4117616`. Any laptop with Wi-Fi and a cable up hit this.

## Results

Brick following the XDJ at +0.80 %, 5 minutes, all 645 beats, timed from
the recorded clicks:

| | after | before |
|---|---|---|
| offset | +9.55 ms, constant | — |
| round it | 50 % within 0.58 ms, 99 % within 1.97, worst 2.27 | p90 6.1 ms; 16-19 ms slips; 37 and 88 ms beats |
| beat to beat | 0.18 ms | ~3 ms |
| beats > 5 ms off | 0 | several a minute |
| drift | +0.055 ms/min | — |
| underruns | 0 | 4 in 3 min |
| late output wakes | 4, all absorbed | each a dropout or a slip |

Every 30 s stretch between +9.25 and +9.85 ms. The deck's own log agreed:
median 0.5 ms, worst 3.7 over 583 readings.

Desktop (wired, MAYA44 through ALSA `sysdefault:CARD=USB`, full R3) before
fix 9: +21.6 ms, but runs of beats 10 ms late (above). After fix 9 the
deck's log is clean; a recorded run is still to do (the XDJ was playing a
louder track, clipping the MAYA 75 % of the time, so its clicks could not be
found).

## What is left: a fixed offset per setup

The Brick is heard 9.5 ms after the XDJ, the desktop through the MAYA
21.6 ms. Steady, so not instability, but audible on a click. The offset has
four parts, each needing its own handling:

| part | from | handling |
|---|---|---|
| 1. our output's buffering | the card's queue | automatic: the card reports its timing every callback (why the Brick's 6 144 buffer did not move SYNC) |
| 2. what the output hides | Bluetooth, a USB interface's converters and URB queue, an outboard DAC, some ALSA plugins | MENU → OUTPUT LATENCY, per output device, by ear (`f852353`); to be read from the system |
| 3. the network | the earliest packet still has the minimum path: ~0.2 ms wired, a few ms on Wi-Fi | measured live (perhaps by timing a probe to the master), else per network |
| 4. the master itself | where a player's beat packet sits against its own sound: fixed per model | a table per model, from the name it announces, measured once per model on this bench |

The desktop is wired and still further behind than the Brick on Wi-Fi, so
part 2 dominates here: the MAYA's USB path hides ~12 ms more than the
Brick's codec. Part 4 is in both and is not separated yet: a recorder that
stamps captured clicks with the card's capture time against the master's
packets on the wire would measure it with no second deck.

**Plan** (revised 2026-12-17, [design/latency-compensation.md](../design/latency-compensation.md)):
read parts 1-3 from the system the way a DAW reads its driver (ALSA status
timestamps / PipeWire, CoreAudio, AAudio, WASAPI), keep a table per master
model for part 4, and calibrate only what the system does not report (a mic
round trip, hearing the master, by ear in MENU as the last resort). A typed
offset per setup is the fallback, not the answer.

## Found on the way

- **An XDJ-1000MK2 cannot browse OpenDeck over LINK.** It sees "USB" and the
  track count (status packets), mounts the NFS share, asks the database
  server for the root menu (slot 4), gets 8 rows and hangs up: it browses a
  linked stick from its rekordbox `export.pdb`, which OpenDeck does not
  serve. The CDJ-3000 browses through the database server and works. Needed
  for any factory XDJ/NXS2: build `export.pdb` (and ANLZ) from the library.
- **The XDJ-1000MK2 does not play FLAC** (WAV, MP3, AIFF, AAC do).
- **A cut-off WAV** (header says 10 minutes, 8 s of audio: an upload that
  stalled) loaded as 10 minutes with nonsense tempos. Should load as what is
  there.
- **A bare click track** (`click126.wav`, accented downbeat) analysed as
  84 BPM, two thirds of 126. The kick track reads 128.0003 (fit noise; a
  snap to two decimals would read 128.00 as rekordbox does).
- **The "fixed period through a sound server" warning** fires for TrimUI's
  `default`, which is a dmix, where the buffer is set on purpose.
- **A deck with no output device yet counts its silence as underruns**
  ("AUDIO UNDERRUN: 24 events" while waiting for the MAYA).
- **MAYA44 USB:** its inputs and outputs share one clock (a second stream at
  another rate is refused: open the recording first, at 48 kHz); its dmix
  takes integers only (OpenDeck plays float: use `sysdefault:CARD=USB`); the
  Master playback control sits at 0 (raise it for a loopback); no internal
  loopback.
- **TrimUI:** apps run from `/tmp/cmd_to_run.sh` by
  `/usr/trimui/bin/runtrimui.sh`; MainUI ignores SIGTERM. The Brick's DHCP
  address moved .59 → .55 → .63 in two days: find it by MAC, and check its
  SSH host key against the one recorded for its old address
  (`-o HostKeyAlias`) rather than accepting a changed key.
- **rekordbox under Wine:** menus are separate X windows named `menu`; clicks
  land after `xdotool windowactivate --sync`; a left click on a track title
  starts renaming it (right-click elsewhere on the row); quit from File →
  Exit (it ignores the window close); it keeps the stick's
  `exportLibrary.db` open until it quits.

## Reproducing

1. `tools/deckbench/sync_track.py "SYNC Test 128.wav"`; analyse and export
   it with rekordbox to the master's stick; put it on the follower.
2. Both outputs into one interface; master playing, MASTER, SYNC off; the
   follower playing it, SYNC on.
3. `arecord -D hw:<card> -c 4 -r 48000 -f S16_LE -d 300 rec.wav` (before the
   follower opens the same card, if it does).
4. `tools/deckbench/two_deck_clicks.py rec.wav --follower 1/2 --master 3/4`.
5. On a machine on the network more than once:
   `tools/deckbench/link_copies.py --from <master's address>`.
