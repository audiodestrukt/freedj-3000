# Testing with Deckbench

[Deckbench](https://github.com/commit-collective/deckbench) simulates Pro
DJ Link players and a mixer on one machine and records everything on the
link. OpenDeck runs beside it on the loopback.

## Setup

```sh
git clone https://github.com/commit-collective/deckbench ~/sandbox/thirdparty/deckbench
cargo build --release -p opendeck-app
```

Python 3.8+, `xvfb-run`. Linux: OpenDeck with `OPENDECK_LINK_IFACE=lo`
broadcasts to `127.255.255.255`, which Deckbench's sockets hear.

## Checks

```sh
make deckbench                                  # build, then every check
tools/deckbench/suite.py --only sync,master     # some of them
tools/deckbench/suite.py --keep target/tmp/db   # keep the logs and the bench's view
```

`tools/deckbench/suite.py` starts Deckbench with two decks on the loopback
(players 2 and 3; 2 playing at 126 BPM, the tempo master) and OpenDeck
headless beside them as player 4 on `lo`, driven by an `OPENDECK_SCRIPT`.
Each check reads the bench's own view of OpenDeck, as another player sees it:

| Check | Passes when |
|---|---|
| `sync` | after SYNC, OpenDeck reports 126 BPM, synced, its beats within 0.05 beat of the master's |
| `trackinfo` | the bench reads OpenDeck's loaded track from its dbserver. **Known failure (XFAIL)**: Deckbench reads 12 arguments a message at most, our rows carry a CDJ-3000's 16 ([#62](https://github.com/audiodestrukt/freedj-3000/issues/62)) |
| `waveform` | the bench reads OpenDeck's overview, detail and beat grid, the grid at the track's tempo |
| `follow` | the master moves 126 → 130 BPM after SYNC; OpenDeck, synced, reports 130 |
| `master` | after MASTER, OpenDeck is the tempo master and player 2 has let go |
| `lead` | OpenDeck, the master, moves its pitch +2 % (`tempo=2` in the script); player 3, synced, reports the same tempo |
| `loopbeats` | `tools/deckbench/loop_beats.py`: a 1-beat loop sends its beat once each time round, on the same beat of the bar ([link-loop-timing.md](../design/link-loop-timing.md)) |

A known failure prints XFAIL and does not fail the run; one that starts
passing prints XPASS, and its entry in `KNOWN` should go.

**Ports.** The bench runs on the real Pro DJ Link ports (OpenDeck uses
them), with each of its decks bound to its own address. OpenDeck pinned to
an interface (`OPENDECK_LINK_IFACE`) binds its dbserver to that interface's
address only, so the two share 12523 on one machine. Unpinned, OpenDeck
binds every address and the bench's decks would hold the port first.

Run it before and after any Link change; it is loopback-only, and takes
MASTER, which never belongs on a network with real decks.

## Two OpenDecks: `pair.py`

```sh
make link-pair-suite                             # build, then every check
tools/deckbench/pair.py --only together          # one of them
```

The suite above tests OpenDeck against simulated CDJs; this one tests two
OpenDecks against each other (an iPad and a Mac on one network). Each is
its own device on the loopback with `OPENDECK_LINK_ADDR=127.0.0.N` (A at
.11 as player 1, B at .12 as player 2): it binds the Link ports at that
address, and at 127.255.255.255 for broadcasts, and sends from it, so a
status or a master handoff unicast to one reaches that one. (Two on plain
`lo` both sit at 127.0.0.1 and never see each other as master.) A
Deckbench deck, player 5, on and never playing, is the observer: the
checks read the status both send it. Decks boot paused
(`OPENDECK_AUTOPLAY=0`), play into a null sink, and run in a process group
each, killed between scenarios.

| Check | Passes when |
|---|---|
| `together` | both press PLAY in the same frame (`OPENDECK_SCRIPT_EPOCH`: one script clock for both), SYNC on, B 4 % slower, hearing Link 150 ms late as over Wi-Fi (`OPENDECK_LINK_LATENCY_MS`). Both take master; from 6 s after PLAY exactly one is, and the other plays at its tempo. Fails without 3fef481: both stay master, B at its own 4 % slower |
| `synced` | A plays first and takes master on its own; B, SYNC on, plays at A's tempo |
| `handoff` | MASTER on B: B is master, A lets go; B +3 %: A follows |
| `handback` | MASTER on A: A is master again; A −3 %: B follows |
| `leave` | A (the master) quits: B takes master and plays on |
| `rejoin` | A comes back (a new process, as an iPad back from the background), playing, SYNC on: B stays the only master, A follows |

A deck takes 4–9 s to decode and claim its number, so a deck that has to
come second starts only once the first is on Link, and each check is timed
from when its deck appeared.

`OPENDECK_LINK_ADDR` takes only a 127.x address, and
`OPENDECK_LINK_LATENCY_MS` works only with it: these runs take MASTER and
must never reach real decks.

Not covered yet: the pitch fader (the script has only the ± buttons), and
the XDJ in the mix (Dan's rig).

## SYNC over minutes: `drift.py`

```sh
make link-drift-suite                            # build, then every configuration
tools/deckbench/drift.py --only r36 --secs 120   # one, for longer
```

`suite.py`'s `sync` looks once, 7 s after SYNC, and only at the beats
OpenDeck sends. A deck can send every beat on time and still be heard
late, so this one listens too. A Deckbench CDJ is tempo master at 126 BPM;
OpenDeck, SYNC on, plays a generated 120 BPM click track (the stretcher at
+5 %) into a null sink, recorded with `parec`. For `--secs` after SYNC
settles it measures against the master's beat timeline:

- **link**: the phase of OpenDeck's beats as the bench sees them;
- **audio**: when each click is actually played (less the recorder's own
  latency, measured first by playing a click straight into the sink).

Each gets a mean offset, a worst moment and a slope (ms of drift per
minute). It passes under 2 ms/min of drift, 0.05 beat of link error,
±10 ms of audio wobble and 40 ms of audio offset.

| Configuration | As |
|---|---|
| `desktop` | default stretcher (R3), 44.1 kHz |
| `r36` | the R36 launcher: WSOLA, device at 48 kHz, 48 kHz track |
| `r36-44k` | WSOLA at 48 kHz playing a 44.1 kHz file (resampled on load) |
| `r36-1cpu` | `r36` on one core (`taskset`), a busy handheld |
| `bungee` | the Bungee stretcher at 48 kHz |
| `skew` | desktop, the master playing 126.006 and sending 126.01 (32 ppm) |

What it found first (0.3.44): every configuration sent its beats within
0.01 beat of the master's and was **heard 75–79 ms late**. That was
PipeWire's buffering, which the heard position never counted. The output
now reports its latency from cpal's callback timestamps
(`AudioStats::out_latency_frames`), and `OPENDECK_OUTPUT_LATENCY_MS` adds
what a device hides (Bluetooth, an outboard converter). Through PipeWire's
ALSA plugin cpal sees only 13 ms of it, so the desktop still measures
~75 ms late: open.

Then the R36 settings drifted −6 ms/min by ear with Link exact: WSOLA
spliced each chunk 0–15 ms after the nominal position and the choice
crept and wrapped (a ±5 ms sawtooth). The search is now centred and
prefers the centre: 0.7 ms/min, ±0.5 ms. And `skew` (the master's clock
32 ppm off what it sends, as two real devices are) showed SYNC's 0.01 beat
dead band riding to its edge and snapping back; SYNC is now a PI loop
whose standing trim learns the clock difference.

## By hand

```sh
cd ~/sandbox/thirdparty/deckbench && python3 -m deckbench --numbers 2,3 --on
OPENDECK_LINK_IFACE=lo target/release/opendeck --player 4 --link-send track.mp3
```

Open http://127.0.0.1:8750/: OpenDeck shows as a player card with its
strip, beats and loop.

## Limits

- OpenDeck's listeners use `SO_REUSEPORT`, so unicast packets to Deckbench
  (CDJ-3000 Absolute Position) can land on OpenDeck's own socket instead.
  With `OPENDECK_LINK_ADDR` they don't.
- Never run a master-taking OpenDeck on the real LAN; the loopback is fine.
