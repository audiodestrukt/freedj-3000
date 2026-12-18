# SYNC "drifting": late by the output's hidden buffer, and by Wi-Fi

**Status:** three causes found and fixed (2026-12-14), in the commit
carrying this write-up; one part of Wi-Fi's error cannot be removed from
timing alone (below). Still to do: the R36 re-measured against the XDJ by
ear without `OPENDECK_OUTPUT_LATENCY_MS`.
**Affected:** every Linux deck through ALSA (PipeWire's ALSA plugin most:
the desktop, a Pi with PipeWire; and the R36), every deck on Wi-Fi, and the
Bungee stretcher. Since the start.
**Reported by:** a tester, via Dan: SYNC "wasn't keeping sync, like it was
drifting, not a constant offset". Also: decks4all (with its own Wi-Fi sync
since 1.34) "keeps sync better".

Part of the whole SYNC story: [sync-stability.md](sync-stability.md).

---

## What the tester heard

Over 4-minute runs SYNC does not drift: the slope was within ±2.5 ms/min in
every configuration, wired or Wi-Fi (`a973502`). What a DJ hears as "not
keeping sync" is two things on top of each other:

1. **The deck is heard late**, by everything the output queues that the
   deck never counted: ~73 ms through PipeWire here, ~85 ms on the R36 into
   the MAYA44. SYNC lines up the deck's *count* of what is playing with the
   master's beat; the sound comes out that much later.
2. **On Wi-Fi it also wobbles**, because SYNC took each beat packet's
   arrival as the moment the master's beat fell. Packets on Wi-Fi arrive
   late (a few ms), jittered (tens of ms) and in bursts: a phone or tablet
   in power save only wakes for the access point's beacon (~102 ms), and the
   AP holds broadcasts for it. The beat moved ±10 ms beat to beat, on a
   mean ~75 ms late.

130-150 ms late, rubbing ±10 ms, is more than a 16th note at 126 BPM: two
kicks, flamming, moving about. Heard against a master, that is "drifting".

## How it was measured

- `tools/deckbench/drift.py` (loopback; a Deckbench CDJ is master; the deck
  plays a click track into a null sink, recorded): link error, audio error,
  slope, wobble, per configuration. Its `wifi` / `wifi-r36` configurations
  run Link through `prodj::LinkNet` (`OPENDECK_LINK_LATENCY_MS`,
  `_JITTER_MS`, `_BURST_MS`): 20 ms late, 0-40 ms jitter, delivered on a
  102 ms beacon.
- `tools/deckbench/realdeck.py` and `heard_sync.py`: the real XDJ-1000MK2
  as master, the R36 synced to it, both into one MAYA44 (XDJ on input 1,
  R36 on input 2), the same track on both, cross-correlated in 4 s windows.
  One interface times both, so no reported latency or calibration is in it.
- New unit tests (below) pin each cause.

## Cause 1: ALSA's queue was invisible (the big one)

cpal's ALSA backend waits until the buffer has room for a period, then asks
the deck for *all* the room there is and fills it. With its default
settings (25 ms periods, 100 ms buffer) the buffer is 4 800 frames at
48 kHz, and every callback after the first fills 1 280. So when a callback
runs, 3 520 frames (73 ms) are already queued ahead of what it writes.

cpal tells the deck when its buffer will be heard from ALSA's status delay.
Logged per callback (`audio: the output reports … (heard X ms after the
callback, N-frame buffers)`), through PipeWire's ALSA plugin that delay is
**0.0 ms, every callback**: the plugin does not fill it in. The deck counted
only half a callback (13.3 ms), and was heard ~60 ms later than it
believed. The measured excess moved with the buffer exactly as the queue
does:

| ALSA buffer (through PipeWire) | queued ahead of each write | measured excess (3 runs) |
|---|---|---|
| default, 4 800 frames, 1 280 per callback | 73 ms | +60, +64, +69 ms |
| `OPENDECK_AUDIO_PERIOD=2048`, 512 per callback | 32 ms | +21, +23, +25 ms |

(the ~9 ms between the two columns is the bench's calibration, which plays
its reference click through `paplay` and so counts paplay's own output
delay as the recorder's.)

**Fix** (`audio_cpal::alsa_lead_s`): the largest buffer the output ever
asks for is the whole buffer (the first callback fills it empty), so what
is queued ahead of a callback is that size less this callback's frames.
The deck now takes the larger of that and the device's own figure. A device
that reports more (CoreAudio, AAudio, a hw card that fills in its delay)
keeps its figure; CoreAudio's fixed-size buffers add nothing.

Test: `audio_cpal::lead_tests::what_is_already_queued_plays_first`.

## Cause 2: Bungee's sound ran a grain behind its own count

To find which part of the remaining offset was the deck's own accounting,
`audio::heard_accounting_tests` plays clicks through the real processor,
stretcher, ring and `Render` into a stand-in device with no latency, and
checks, at the moment each click comes out, where the deck said it was.

| stretcher | at 1x | at 1.05x (synced faster) |
|---|---|---|
| Rubber Band R3 | +0.02 ms | +0.24 ms |
| WSOLA | +0.02 ms | −0.07 ms |
| Bungee, before | **+21.3 ms** | **+21.4 ms** |
| Bungee, after | +0.00 ms | +0.09 ms |

So R3 and WSOLA were already exact; the whole problem was outside the deck.
Bungee's shim delivers each grain's output covering the hop *before* the
position it asked for, two synthesis hops (1 024 frames at 48 kHz) behind
the input it has counted. The shim now says how far behind
(`od_bungee_output_delay`, from where the next frame falls between the two
grains it came from), and the deck counts it as not yet heard
(`PipelineStage::output_delay_frames`, 0 for the others).

Tests: `the_heard_position_is_what_comes_out_at_normal_speed` and
`…_when_synced_faster`, run once per engine (`OPENDECK_STRETCH=…`).

## Cause 3: SYNC timed beats by when the packet arrived

**Fix** (`prodj::MasterBeats`): a packet is never early, only late, and
the master's beats are evenly spaced. So every arrival says "the beat fell
at or before this", and carried forward a whole number of beats, the
earliest of the last 64 arrivals (~30 s at 126 BPM) is the best estimate
of when the latest beat fell. SYNC's phase loop now measures where the deck
was *at that moment* (its position now, less the time since), instead of
where it is when the loop notices the packet. On a wire nothing changes
(every packet is about as early as any other). A tempo change starts the
window over.

What it cannot do: the model's beacon (102 ms) is almost exactly 3/14 of a
126 BPM beat, so which part of the beacon wait a beat gets changes only
slowly, and that slowly-moving part is a bias no window of arrivals can
see. In the unit test's Wi-Fi model the beat times go from 90 ms late,
wandering over 125 ms, to 34 ms late, wandering over 22 ms (the network's
fixed 20 ms is the floor). Real beacon intervals are 102.4 ms and tempos
vary, so on a real network the slow part cycles faster and averages out
better, or worse at an unlucky tempo. The rest needs the master's packets
not held for the beacon: OpenDeck already sends its own beats by unicast
too (not held), so OpenDeck-to-OpenDeck sync is better off than
XDJ-to-OpenDeck.

Test: `prodj::claim_tests::beats_through_wifi_are_timed_by_the_earliest_arrivals`.

## Results

`tools/deckbench/drift.py --secs 180` (3 minutes after SYNC settles, a
click every beat), before (`a973502`, and the baseline run this morning)
and after. **Audio** is the recorded clicks against the master's beat,
positive = late; **link** is the beats OpenDeck sends, as the bench hears
them (negative = behind, i.e. late).

| configuration | audio before | audio after | wobble before → after | slope after | link after |
|---|---|---|---|---|---|
| desktop (R3, 44.1 kHz, PipeWire) | +56 ms | −24 ms* | ±0.4 → ±0.3 ms | +0.11 ms/min | −0.002 beat |
| r36 (WSOLA, 48 kHz) | +60 ms | −29 ms* | ±0.7 → ±0.5 ms | +0.02 ms/min | −0.002 beat |
| skew (master clock 32 ppm off) | — | −25 ms* | ±0.3 ms | +0.06 ms/min | −0.000 beat |
| bungee | — | −31 ms* | ±0.3 ms | −0.12 ms/min | −0.002 beat |
| wifi (Link through the Wi-Fi model) | +130 ms | +11 ms* | ±10.4 → ±7.6 ms | −1.2 ms/min | −0.081 beat (38 ms late; was ~97) |
| wifi-r36 | +150 ms | +5 ms* | ±9.9 → ±7.3 ms | +2.2 ms/min | −0.074 beat (35 ms late) |

\* The absolute audio figures in this run are 28 ms "early" by the
calibration alone: the bench measured its recorder at 28.0 ms this time,
12.0 ms in the runs before it (same machine, same sink). The calibration
plays a click with `paplay` and times it from when paplay starts, so it
counts paplay's own startup and output delay, and those vary. With the
12 ms figure the wired decks sit at −8 to −15 ms; short runs earlier the
same afternoon, with a 12 ms calibration, read −9 to −15. The wobble, the
slopes and the link column do not depend on it. The R36-against-the-XDJ
recording (one interface, no calibration) is the check that settles the
absolute number.

Wired: on the beat within the bench's resolution; no drift (all slopes
under 0.12 ms/min over 3 minutes). Wi-Fi: about 60 ms closer and a quarter
less wobble, still failing the bench's Link limits (worst beat 0.11, limit
0.05): the slow beacon bias (cause 3) is what is left, as the unit test
predicts (34 ms).

## Why decks4all might "keep sync better"

decks4all 1.34's Wi-Fi sync is its own protocol between its own devices
(UDP 46820), with a PLL and each device playing its own audio. Two decks of
the same build on the same hardware have the same hidden output delay, so
it cancels: both are late by the same amount and sound together. OpenDeck
syncs to a *Pioneer* master whose sound is not late, so its own hidden
delay was all heard. Not yet measured side by side.

## Still open

- The R36 against the XDJ by ear, without the hand-set
  `OPENDECK_OUTPUT_LATENCY_MS=77` (turned off on the unit 2026-12-14; it
  measured +7.5 ms with it).
- The tester's setup (device, Wi-Fi or wired, which master) to confirm the
  diagnosis.
- drift.py's calibration counts paplay's output delay (~9 ms): absolute
  audio offsets read that much early.
