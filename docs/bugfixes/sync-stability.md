# SYNC stability: everything that went into it

**What this is:** the whole story of making a synced OpenDeck stay on the
master's beat *by ear*, from the first Pro DJ Link packet (2026-08-25) to
the handheld sawtooth fixes and OUTPUT LATENCY (2026-12-18). Every fix,
its commit, how it was found and what it measured. The three detailed
write-ups it draws on:

- [sync-drift-by-ear.md](sync-drift-by-ear.md): 2026-12-11/12, the first
  test that *listened* (output latency, WSOLA splices, the phase loop, the
  analysed tempo).
- [sync-late-on-wifi-and-pipewire.md](sync-late-on-wifi-and-pipewire.md):
  2026-12-14, the ALSA queue PipeWire hides, Bungee's lag, Wi-Fi beats
  timed by the earliest arrivals.
- [handheld-sync-sawtooth.md](handheld-sync-sawtooth.md): 2026-12-16/17,
  nine causes of a slide-and-snap on the TrimUI Brick, measured with both
  decks recorded together.

Plan for what is left: [design/latency-compensation.md](../design/latency-compensation.md).
Soak test still to build: [TODO.md](../TODO.md#sync-latency-and-soak).

---

## Where it stands (2026-12-18)

| | |
|---|---|
| **Drift** | gone: under 0.1 ms/min on every bench configuration; the Brick against a real XDJ +0.055 ms/min over 5 minutes |
| **Wobble round the offset** | Brick vs XDJ, 645 beats: 50 % within 0.58 ms, 99 % within 1.97, worst 2.27, no underruns |
| **Fixed offset** | still there, constant per setup: the Brick +9.5 ms, the desktop into a MAYA44 +21.6 ms behind an XDJ-1000MK2. MENU → OUTPUT LATENCY removes it by ear (per output device, live); reading it from the system is planned |
| **Wi-Fi** | the earliest-arrival filter takes most of the beacon wait out; a slow part of it is left (~15-35 ms in the test model), less on a real network |
| **Not yet confirmed by recording** | the desktop's late-Wi-Fi-copy fix (its log went 35 → 0 false beats); every platform but the Brick, the desktop and the R36 |
| **DVS** | separate path (the record drives the output callback directly): none of this changed it; its own input fix (`58cd066`) awaits a test |

## How SYNC works, and where each fix sits

```
master's beat packet (UDP 50001)
  → network (cable / Wi-Fi; one copy per interface)
  → listener: drop copies [twin filter]; place beats on the master's own
    timeline, timed by the earliest arrivals [MasterBeats]
  → phase loop: compare with where the deck was heard *at that beat*;
    PI correction, the integral learns the clock difference [PI loop]
  → deck speed → stretcher (R3 / R3 short / R2 / Bungee / WSOLA)
  → ring → output callback → card / sound server → speaker
heard position = decoder position − in flight
  in flight = ring + stretcher's own lag + the card's share (counted down
              at real time) + OUTPUT LATENCY (what the output hides)
the beats OpenDeck sends, the playhead and SYNC's phase all come from the
heard position
```

So SYNC can go wrong in three places: the master's beat timed wrong (the
network), the deck's idea of what is heard wrong (the accounting), or the
sound not following the deck's idea (the stretcher, the ring, the output).
Every fix below is one of those.

## Why it took so long

- **Every early test timed packets, not sound.** The beats OpenDeck sends
  were right to 0.01 beat from early on; a deck can send every beat on time
  and still be heard off it, because those beats come from its *estimate*
  of what is playing. Nothing listened until `drift.py` (2026-12-11), and
  nothing recorded two real decks together until the click bench
  (2026-12-16).
- **The causes were stacked, each hiding the next.** Wi-Fi power save
  (36 ms median) buried the dmix's missed wakes, which buried the frozen
  heard position, which buried PLAY-from-cue, each a few ms. Each fix
  showed the next.
- **Most of them live on one kind of hardware.** The desktop (fast CPU,
  big buffers, on time) hid nearly all of the handheld ones; the
  duplicate-beat bug needed a machine on the network more than once.
- **Test doubles were ideal.** Fake outputs that always woke on time and a
  network that never sent copies passed while the hardware misbehaved. The
  new tests build the misbehaviour in (a late output thread, a late Wi-Fi
  copy, a wobbling master, a skewed clock).
- **Real-hardware rounds are slow.** The XDJ plays no FLAC; sends no beats
  for a track rekordbox has not analysed; cannot browse OpenDeck over LINK;
  the MAYA44 shares one clock between recording and playback; the Brick
  slept, changed address and dropped off Wi-Fi.

## Every fix, in order

### Phase 0: speaking Pro DJ Link (2026-08 to 2026-12-09)

Getting SYNC to work at all, against a real XDJ-1000MK2 and the CDJ-3000
emulator.

| commit | date | fix |
|---|---|---|
| `035d06d` | 08-25 | send status, tempo-master handoff, SYNC follow |
| `3a25ad3` | 08-25 | listen for beats on **UDP 50001** (only 50002 before: a real XDJ was silent) |
| `ea6dd13` | 08-25 | the playhead phase-locked to the audio clock (the heard position is born) |
| `6d443d5` | 08-26 | SYNC BPM: the sender used the start-up track's grid, never the loaded one (130 BPM master → 120.5 shown) |
| `7dc1350` | 08-26 | the playhead locks to the *fresh* heard position, not a lagged average (it was ~0.33 s behind) |
| `dd1eee1`, `b7eb832` | 08-26 | taking master from a real XDJ: status byte 0x1f must be 0x01; take master only on the Mh hand-off |
| `88dd6fd` | 08-27 | broadcast on an interface that reaches the players |
| `a8ad3fb` | 09-22 | iOS: dead sockets after suspend recovered without spinning; other-deck phase smoothed over Wi-Fi |
| `1111871`, `89911bf` | 09-22 | a silent master is forgotten; a synced deck promotes itself when its master vanishes |
| `7f65ccc` | 11-08 | SYNC holds a jog-bend phase offset (CDJ-3000 SHIFT GRID) |
| `f8bd53e` | 11-12 | beat packets carry the track BPM, not the pitched one |
| `bc6a482`, `c7d1fc5` | 11-18, 11-28 | no dropouts on a device taking two periods at once (Pi + UCA202); fill the ring only as far as the output needs |
| `ea7d22d`, `ec5b184` | 11-28 | in-flight read from the real ring length (it underflowed); the heard playhead runs backwards in reverse |
| `176d46f`, `7602d5c`, `3fef481` | 12-09 | two OpenDecks tested against each other; pitch changes cross Link both ways; two AUTO masters settle on one |

### Phase 1: the first test that listened (2026-12-11 to 12-13)

Users via Dan: "sync isn't working on these devices and timing is
drifting". `tools/deckbench/drift.py` (`make link-drift-suite`) records the
deck's clicks against a Deckbench master. Detail:
[sync-drift-by-ear.md](sync-drift-by-ear.md).

| commit | cause | before → after |
|---|---|---|
| `0c2600e` | the output's own latency never counted (all platforms) | clicks 75-79 ms late with Link beats exact |
| `9d66c0d` | WSOLA spliced 0-15 ms from where the deck thought (R36) | −6.2 ms/min sawtooth → +0.7 ms/min ±0.5 |
| `9d66c0d` | SYNC rode a 0.01-beat dead band; two crystals always differ | −1.56 ms/min → −0.08 (PI loop, integral learns the clock) |
| `1e7ef36` | the analysed tempo 10-17 ppm off | +0.96 ms/min → +0.02 |
| `76262bc` | heard position inside a loop (Link's paused position, DVS pick-up) | wraps correctly |

### Phase 2: the hidden buffer and Wi-Fi (2026-12-14)

A tester via Dan: SYNC "wasn't keeping sync, like it was drifting, not a
constant offset". It was not drifting; it was late and, on Wi-Fi, wobbling.
Detail: [sync-late-on-wifi-and-pipewire.md](sync-late-on-wifi-and-pipewire.md).

| commit | cause | before → after |
|---|---|---|
| `96fe63a` | ALSA's queue invisible through PipeWire (it reports 0 delay) | +56-60 ms late → on the beat within the bench's calibration |
| `96fe63a` | Bungee's sound a grain (21 ms) behind its own count | +21.3 ms → +0.00 |
| `96fe63a` | SYNC timed beats by when the packet arrived; Wi-Fi holds broadcasts for the beacon | Wi-Fi model: +130 ms ±10.4 → +11 ms ±7.6 (MasterBeats: the earliest of 64 arrivals) |
| `a973502` | (bench) Link test network with latency, jitter and beacon bursts | drift on Wi-Fi measurable |
| `5e3dfd3` | (bench) handhelds against a real deck: `realdeck.py`, `heard_sync.py` | — |

### Phase 3: the handheld sawtooth (2026-12-16/17)

Dan, XDJ-1000MK2 master, the TrimUI Brick synced on Wi-Fi: it "drifts in
between corrections". Measured with a generated click track on both decks,
both into one MAYA44, analysed click by click (`two_deck_clicks.py`).
Detail: [handheld-sync-sawtooth.md](handheld-sync-sawtooth.md).

| # | commit | cause | where |
|---|---|---|---|
| 1 | `f07d46a`, `c955f49` | Wi-Fi power save: every beat waited for a beacon (36 ms median, 327 max → 3.9 median) | TrimUI launcher |
| 2 | `39b3785` | the Brick slept mid-set (no button pressed on SYNC) | TrimUI launcher |
| 3 | `f07d46a` | the master-beat filter started over on every 0.05 % tempo move (a pitch ride, a DVS master) | engine, all |
| 4 | `401678d`, `2965a5b` | full R3 not real time on the Brick (1.26 of a core); R3 short 0.36 | engine, all |
| 5 | `84bcad7`, `08ce1f6` | the ring ran dry when the output asked for a whole buffer at once (85 ms) | engine, all |
| 6 | `103bdf4` | TrimUI's dmix lets its client miss a wake every ~10 s; 6 144-frame buffer leaves 42 ms margin | TrimUI launcher |
| 7 | `fabce7f` | a late output thread froze then jumped the heard position; the card's share now counts down at real time | engine, all |
| 8 | `3192c79` | PLAY from a cue started from an empty ring; a paused deck now primes it | engine, all |
| 9 | `4117616` | a late Wi-Fi copy of the master's beat (multi-homed machine, up to 113 ms late) taken as a new beat | engine, all |

Result, Brick vs XDJ, 5 minutes: offset +9.55 ms constant, 99 % of beats
within 1.97 ms of it, 0 underruns, +0.055 ms/min. Before: 16-19 ms slips
every 20-60 s, single beats 37 and 88 ms off.

### Phase 4: the fixed offset (2026-12-17/18)

| commit | what |
|---|---|
| `487f51d` | the sawtooth write-up; `sync_track.py`, `two_deck_clicks.py` (self-test in CI), `link_copies.py` |
| `ef2059a` | plan: latency read from the system like a DAW (four parts: card buffering, hidden output delay, network, the master model's beat-to-sound); TODO for an all-platform soak |
| `f852353` | **MENU → OUTPUT LATENCY**: 1 ms either way (arrow keys, D-pad, the row's halves on touch), −100 to +250 ms, per output device, live: a synced deck slides while you listen |
| `b91a7c6` | the TrimUI zip (Brick, Brick Pro, Smart Pro) built in CI beside the R36 one and published in releases |

## Measured, over time

The same question each time: how far is the synced deck's *sound* from the
master's beat?

| when | setup | heard offset | wobble | drift |
|---|---|---|---|---|
| 12-11 before | desktop, drift.py | +75-79 ms | — | up to +3.8 ms/min |
| 12-11 before | R36 (WSOLA) | — | ±5 ms sawtooth | −6.2 ms/min |
| 12-12 after phase 1 | desktop / R36 | +46-55 ms (PipeWire hides) | ±0.5 ms | ≤0.6 ms/min |
| 12-14 after phase 2 | desktop / R36, wired model | on the beat (bench resolution) | ±0.3-0.5 ms | ≤0.12 ms/min |
| 12-14 after phase 2 | Wi-Fi model | +11 ms (was +130) | ±7.6 ms (was ±10.4) | ~1-2 ms/min |
| 12-16 before phase 3 | Brick vs real XDJ, Wi-Fi | — | p90 6.1 ms; 16-19 ms slips | — |
| 12-16 after phase 3 | Brick vs real XDJ, Wi-Fi | +9.55 ms constant | 99 % within 1.97 ms | +0.055 ms/min |
| 12-16 after phase 3 | desktop + MAYA44 vs XDJ | +21.6 ms constant | runs of 10 ms late beats (fix 9 since) | ±0.26 ms/min |

## The bench and tools

| tool | what it measures |
|---|---|
| `tools/deckbench/drift.py` (`make link-drift-suite`) | one deck's clicks vs a Deckbench master, on this machine; Wi-Fi model configs |
| `tools/deckbench/realdeck.py`, `heard_sync.py` | a real master and a deck into one interface, cross-correlated |
| `tools/deckbench/remote_deck.py` | a deck on another machine: its clicks vs the master's beat packets |
| `tools/deckbench/sync_track.py` | the click track: minutes long, exact tempo, kick + 3 ms 2 kHz click + hat, −13 dBFS |
| `tools/deckbench/two_deck_clicks.py` | two decks recorded together, click by click; which deck moved; `--selftest` in CI |
| `tools/deckbench/link_copies.py` | how many copies of each beat arrive, on which interface, how late |
| `crates/app/examples/alsa_wakes.rs` | how an output's callbacks arrive (late wakes, lead) |
| `crates/app/examples/rt_budget.rs` | stretcher CPU per engine on the device |
| `make link-pair-suite` | two OpenDecks against each other |
| `prodj::LinkNet` (`OPENDECK_LINK_LATENCY_MS`, `_JITTER_MS`, `_BURST_MS`) | a Wi-Fi-like network in tests and drift.py |

The tests that pin each cause (user-level, event in, deck out):
`a_wobbling_master_over_wifi_keeps_its_clean_beats`,
`beats_through_wifi_are_timed_by_the_earliest_arrivals`,
`a_late_wifi_copy_of_the_masters_beat_is_not_a_new_beat`,
`a_skewed_master_clock_is_learned_not_chased`,
`clicks_land_where_the_deck_says_they_do` (WSOLA),
`the_tempo_is_exact_to_a_few_ppm`,
`the_heard_position_is_what_comes_out_*` (per engine),
`what_is_already_queued_plays_first` (ALSA lead),
`a_late_output_thread_does_not_move_the_heard_position`,
`play_from_a_cue_is_heard_on_the_first_buffer`,
`output_latency_steps_both_ways_in_the_menu_and_the_deck_counts_it`,
`tools/ci/test-trimui-launch.sh` (power save, sleep, buffer).

## Still open

1. **The fixed offset, automatically.** Read the system's output latency
   per backend (ALSA status timestamps / PipeWire, CoreAudio, AAudio,
   WASAPI); a table of each master model's beat-to-sound offset;
   calibration (mic round trip, hearing the master) for the rest.
   OUTPUT LATENCY by ear is the manual override meanwhile.
2. **Confirm the desktop's late-Wi-Fi-copy fix by recording** (one 5-minute
   click run).
3. **The all-platform soak** (1-hour runs; every platform, master and
   network; pitch moves, handoffs, loads; CPU, heat, memory, battery):
   [TODO.md](../TODO.md#sync-latency-and-soak).
4. **Wi-Fi's slow beacon bias** cannot be removed from timing alone; the
   rest needs packets not held for the beacon (OpenDeck already sends its
   own beats by unicast too).
5. **OUTPUT LATENCY with two decks**: the setting changes the deck whose
   MENU it was set from; the other picks it up at the next launch.
6. **Smaller, found on the way**: the XDJ cannot browse OpenDeck
   (`export.pdb` + ANLZ needed); a cut-off WAV loads with a nonsense tempo;
   a bare click track reads at 2:3 tempo; TrimUI's misleading dmix warning;
   startup silence counted as underruns; WSOLA loses very short transients
   at large tempo changes; drift.py's calibration counts paplay's delay.

## Lessons

- **Measure the sound, with two real decks into one interface.** Whatever
  the interface adds is common and drops out; no calibration needed.
- **Ask each deck which one moved.** Each deck's own click-to-click
  intervals say whose timing broke, before any theory about why.
- **Build the misbehaviour into the test double**: late wakes, whole-buffer
  requests, copies of packets, skewed clocks, a wobbling master.
- **Fix the biggest cause first and measure again**; the next one is only
  visible once it is gone.
- **Count what is heard, not what was sent**: every figure SYNC uses comes
  from the heard position, so every buffer between the decoder and the
  speaker has to be in it.
