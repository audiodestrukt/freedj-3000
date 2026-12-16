# Overlink: a deck's audio to Overdeck over ethernet

**Status:** draft spec, v0, 2026-11-30. The audio layer exists (freedj's AES67
output, `docs/design/aes67-output.md`, ba5f37e). The timeline, the SDP tags,
the receiver and Overdeck as grandmaster are not built.

## 1. What it is for

Overdeck's mirror slots follow a real player over Pro DJ Link, but Link has
no audio: today the sound comes by cable into an interface, and the mirror is
exact only at each beat (an XDJ-1000 reports beats, not its playhead).

Overlink carries, over the same ethernet as Link:

1. **the deck's audio**, as plain AES67, so any AES67 device can send it
   and any AES67 mixer can take it;
2. **the deck's timeline**: which track position each audio sample came
   from, at what rate, on the same clock as the audio. A mirror then lines
   up its waveform, playhead and beat grid with the sound to the sample,
   including inside a beat, through a scratch, and while paused.

It's the network sibling of the USB "Overdeck link" in Overdeck's
`ARCHITECTURE.md` §5: the same idea, a deck that shows up in the host as if
it were local, with open pieces and no driver.

## 2. Roles

- **Sender:** a deck. freedj (standalone, on a Pi, on an iPad), or any
  player that can send AES67 (the XDJ-1000 report on Discord).
- **Receiver:** Overdeck (the host). Also any AES67 mixer, which uses
  the audio only.
- **Grandmaster:** the PTP clock everyone times by. Preferably Overdeck
  (§4).

## 3. Levels

A sender is at one of three levels. A receiver must handle all three.

| Level | Sends | A mirror gets |
|---|---|---|
| **A: AES67** | main audio + SAP | the sound; the mirror stays beat-accurate from Link |
| **B: Overlink deck** | A + Overlink SDP tags + timeline | sample-accurate playhead, waveform and grid |
| **C: Overlink stems** | B + a stems stream | each stem on its own mixer channel |

freedj today is level A. A modded player that only sends AES67 is level A
forever, and that's fine.

## 4. Clock

- **PTPv2** (IEEE 1588-2008), UDP/IPv4, E2E, domain 0 unless configured.
  This is the AES67 media profile: Sync 8 a second, Announce every 2 s.
- **Media clock:** `mediaclk:direct=0`. An RTP timestamp is PTP time ×
  48 000 / 10⁹, mod 2³². Every stream and the timeline (§6) use this one
  timeline, so they line up with no further exchange.
- **Overdeck is the grandmaster when it can be.** It announces with
  priority1 128, class 248 (the defaults), so a better clock on the network
  (a Dante console set as preferred master) wins. Its PTP time is **driven
  by its audio interface's sample counter**: one PTP second is 48 000
  frames of the interface. Senders follow PTP and pace their packets on it
  (freedj already does), so **every deck runs at the interface's rate and
  nothing is resampled**.
- **When someone else is grandmaster**, Overdeck follows it like a sender
  and converts each input to its interface's clock. The ratio comes from
  the RTP timestamps against the interface's frame count, not from buffer
  fill.
- **No PTP at all** (a sender that can't bind ports 319 / 320): it sends on
  its own clock with `ts-refclk:localmac`. The receiver treats that stream
  as a free-running source and converts its rate from the timestamps' rate.

## 5. Audio streams

Plain AES67 (RTP/AVP, RFC 3550 and 3190):

| Stream | Channels | Port | Level |
|---|---|---|---|
| `main` | 2: the deck's output, L R | 5004 | A |
| `stems` | 8: drums L R, bass L R, other L R, vocals L R | 5006 | C |

- L24, 48 kHz, payload type 96, ptime 1 ms (48 frames). 0.25 ms (12
  frames) is allowed for lower latency. A receiver takes both.
- One multicast group per sender, `239.69.c.d` by default (c.d from the
  sender's IPv4 address). All of a sender's streams share the group, on
  different ports.
- `main` is the deck's output after OUTPUT GAIN, as it would leave a
  sound card. `stems`, when sent, adds up to `main` before gain (a receiver
  can mute one and play the rest). Both carry the same timestamps for the
  same moment.
- **DSCP:** AF41 for audio, EF for PTP and the timeline.

## 6. The timeline

A level B sender sends small UDP datagrams to its group on **port 5008**.
Big-endian, 48 bytes:

| Off | Size | Field | |
|---|---|---|---|
| 0 | 4 | magic | `OLK1` |
| 4 | 1 | version | 1 |
| 5 | 1 | kind | 1 = timeline |
| 6 | 1 | player | the sender's Pro DJ Link player number, 0 if none |
| 7 | 1 | flags | bit 0 playing, 1 reverse, 2 touched (scratching), 3 slip, 4 loop, 5 master tempo, 6 cued, 7 discontinuity |
| 8 | 4 | seq | +1 every datagram |
| 12 | 4 | rtp_ts | a media timestamp: the frame this datagram describes |
| 16 | 8 | position | f64, seconds into the track for the frame at `rtp_ts` |
| 24 | 4 | rate | f32, track seconds per second at that frame: 1.0 normal, 1.06 at +6 %, negative reversing, 0 stopped |
| 28 | 4 | bpm | u32, the effective tempo × 100 (0 = no grid) |
| 32 | 4 | beat | u32, the beat number at that frame (1-based, as Link's; 0 = no grid) |
| 36 | 4 | track | u32, the track's rekordbox / dbserver id as Link reports it (0 = none) |
| 40 | 1 | slot | the Link slot it was loaded from (as Link's status) |
| 41 | 3 | reserved | 0 |
| 44 | 4 | track_hash | u32, the first 4 bytes of SHA-256 over the decoded file's first 64 KiB (0 = unknown); tells two files with one id apart |

**When it's sent:**
- every 10 ms while playing or touched;
- every 100 ms when stopped;
- at once on any jump (CUE, hot cue, beat jump, loop wrap, LOAD, the jog
  grabbed or let go, reverse), with flag 7 set, repeated twice more 1 ms
  apart. Loss is expected, which is why the next datagram restates it all.

**`rtp_ts`** is a real frame of the `main` stream: the one heard first
after the state described. A sender takes it from the same counter it
stamps its packets with, so it is exact.

**Reading it:** the track position of the frame with media timestamp `t`
is `position + rate × (t − rtp_ts) / 48 000`, for `t` from this datagram's
`rtp_ts` until the next one's. Between datagrams that's exact while the rate
holds, which is why a rate change is itself a datagram. Timestamps compare
mod 2³² (signed difference).

The timeline goes to the same group as the audio so one IGMP join brings
both, and with DSCP EF it overtakes the audio in a queue. It's cheap:
4.8 kB/s while playing.

## 7. Discovery

SAP / SDP as AES67 (RFC 2974, to `239.255.255.255:9875`), one SDP per
stream. An Overlink sender adds attributes that AES67 receivers ignore
(RFC 4566 §5.13: unknown `a=` lines are ignored):

```
a=x-overlink:1 role=main player=2 timeline=5008
a=x-overlink:1 role=stems player=2 order=drums,bass,other,vocals
```

- `1` is the protocol version.
- `player` is the Link player number (0 if none). It's what ties the
  stream to a mirror slot.
- `timeline` (on `main` only) means a level B sender, with the timeline on
  that port of the same group.

The session name (`s=`) is the deck's display name, `OpenDeck <host>` for
freedj.

## 8. The receiver (Overdeck)

**Matching a slot to a stream:**

```toml
[[deck]]
plugin   = "OpenDeck.clap"
follow   = 2            # mirror Link player 2 …
overlink = "auto"       # … with the Overlink stream whose player = 2
# overlink = "OpenDeck booth"   # or by SDP session name
# overlink = "239.69.1.20"      # or by group, for a level A sender with no tags
```

**Playing it:** a packet stamped `t` plays when the output's PTP time
reaches `t + L`. The link offset `L` is 2 ms by default (wired, one switch),
configurable, and raised once if packets arrive late. Overdeck reports `L`
as the slot's latency so the mixer aligns it with plugin decks.

**Loss:**
- A missing packet plays as silence and is counted. There's no
  concealment: a 1 ms gap is a click either way, and the count shows a bad
  cable.
- A packet later than `t + L` is dropped and counted.
- A stream silent for 500 ms is gone: the slot goes quiet and its screen
  says NO AUDIO until it returns.

**Into the plugin:** the audio feeds the mirror slot's main input port, as a
cabled input does today (plan 05, step 3, pass-through). The timeline goes
to the freedj plugin through the host, as host-owned buses do. Until the
ODP CLAP extension exists that is a small Overlink-specific extension,
`com.audiodestrukt.overlink`, delivering timeline datagrams stamped with
the block's frame. The FOLLOW deck uses the timeline when it has one, and
Link beats when it doesn't.

## 9. Network

- **Wired only.** Wi-Fi multicast is slow and lossy, and PTP over Wi-Fi is
  only good to milliseconds. A sender on Wi-Fi still works at level A with a
  large `L`, but isn't supported.
- **Bandwidth per deck:**
  - main: 2.4 Mbit/s;
  - stems: 9.6 Mbit/s;
  - timeline: under 0.1 Mbit/s.

  Four decks with stems come to about 50 Mbit/s. Use gigabit, or 100 Mbit
  without stems.
- **Switch:** a small unmanaged switch with only the booth on it, or a
  managed one with IGMP snooping and a querier, so the streams don't flood
  every port. Energy-Efficient Ethernet (EEE) off where it can be turned
  off: it delays PTP.
- **Latency:** about 3 ms: the 1 ms packet, under 0.5 ms through one
  switch, and a 2 ms link offset. That's comparable to an interface's
  input and output stages.

## 9a. Drawing the mirror

How a receiver draws a mirrored deck lives in
[deck-ui-definition.md](deck-ui-definition.md):
- a TCP control channel (`control=` in the SDP tag) for a handshake;
- deck state;
- a UI definition, with a generic mirror as the fallback for any deck that
  sends none.

## 10. Not in Overlink

- **Control of the deck:** ODP (local and USB), Pro DJ Link and MIDI already
  carry it. Commands from a mirror are in deck-ui-definition.md §7.
- **Track files and analysis:** Link's NFS and dbserver carry them; the
  timeline only names the track.
- **Other rates and formats:** 48 kHz L24 only, the one rate every AES67
  device has. A deck resamples on load already.
- **Security:** none. It's a booth LAN, as Link is.
- **Return audio** (a booth or cue mix back to a deck's headphones):
  possible later as an AES67 stream the other way. Not in v0.

## 11. Build order

1. **freedj, level B:**
   - the `x-overlink` tags in its SDP;
   - the timeline datagrams, from the RTP counter in `audio_aes67.rs` and
     the playhead the processor already has;
   - Link player number into the tags.
   - Test: a deck plays a click track; a test receiver reconstructs the
     track position of every click from the timeline within 1 frame.
2. **A receiver in `crates/aes67`:**
   - SAP listening;
   - RTP into a jitter buffer that releases by timestamp;
   - the timeline decoder.
   - Test: freedj → receiver on loopback, the tone back sample-exact at
     the link offset.
3. **Overdeck as grandmaster, from its interface's clock:**
   - a PTP master role in `crates/aes67`;
   - Overdeck feeds it the interface's frame count.
   - Test: two freedj decks for an hour, zero conversion, packet rate
     equal to the interface's.
4. **Overdeck slots:** `overlink = …`, the audio to the slot's input, the
   timeline to the plugin, the latency report.
5. **freedj FOLLOW on the timeline:** the sample-accurate mirror.
6. **Following another grandmaster:** timestamp-driven ASRC (plan 05,
   step 4).
7. **Stems (level C):** freedj sends its four stems when STEMS is on;
   Overdeck gives each a mixer channel.

## 12. Open

- **A preview (cue) stream from the deck:** a second stream, tagged as
  preview, carrying the deck's Touch Cue / Touch Preview voice to
  Overdeck's cue bus, separate from the main audio. Needs an SDP tag for
  the stream's role and a rule for when it is silent (send nothing, or
  silence). Plan in `link-cue.md` §4, step 4.
- **Return audio to a deck's headphones** (§10): the cue mix from
  Overdeck back to a deck, for a deck with its own phones out (a handheld,
  an iPad). Same AES67 stream the other way; what latency is acceptable
  for cueing is the question.

- **What the XDJ-1000 AES67 setup sends:**
  - its channels and packet time;
  - whether it is a PTP grandmaster;
  - whether its audio is before or after the deck's own controls.

  A packet capture with Link running would settle it.
- **Whether the PTP ports can be opened unprivileged on the target OSes:**
  Pi OS needs a sysctl or a capability; iOS and macOS allow it.
- **Whether `rtp_ts` / `position` pairs are fine enough during a
  scratch,** where the rate changes every millisecond. If not, a scratch
  could send a datagram per packet (1 000 a second, 48 kB/s) while touched.
