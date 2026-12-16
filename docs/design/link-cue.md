# LINK CUE: headphone preview over Pro DJ Link

**Status:** not built, 2026-12-16. Nothing in OpenDeck sends or receives
audio over Pro DJ Link today. This page collects what we know so the work
can start from a capture rather than from a guess.

## 1. What the unit does

From the CDJ-3000 manual (`../reference/cdj-3000-features.md`):

| Feature | Behaviour | Page |
|---|---|---|
| **Touch Cue** | Touch the overall waveform while playing: that point plays in the mixer's headphones. The main output carries on unaffected | p.72 |
| **Touch Preview** | The same from a list's preview column, before the track is loaded | p.60 |

Both need a mixer with **LINK CUE**: the player sends the preview audio
over the LINK ethernet, and the mixer puts it on its headphone bus. The main
output and the deck's own playback are untouched, so a preview is a
**second voice** on the player, not a seek.

## 2. What we have today

- **Local hold-CUE preview** (`crates/transport`): plays the main voice
  from the cue while CUE is held. Out of the deck's own output only.
- **Touch on the overview** (`docs/design/cdj-3000-skin.md`, "logic
  exists"): handles the touch as needle search. No second voice, no
  network audio.
- **AES67 output** (`OPENDECK_OUT=aes67`, `docs/design/aes67-output.md`):
  the main output as an RTP stream. Not Pioneer's format, and one stream
  only.
- **Overlink** (`docs/design/overlink.md`): lists "return audio" (a cue
  mix back to a deck) as later, not v0. It has no preview stream from the
  deck yet.
- **Overdeck** has a cue bus (its plan 02, step 1), which a preview could
  land on.

## 3. What we don't know

The LINK CUE wire format is not in this repo and we have not captured it.
To settle:

- **Which mixers take it:** the DJM-V10 and DJM-A9 are believed to;
  check each mixer's manual before relying on a list.
- **Transport:** which ports, unicast or multicast, how the mixer is
  chosen when there are several, whether there is a request/accept
  handshake before audio flows.
- **Audio format:** rate, bit depth, channels, packet size, compression,
  and how it's timed (PTP, a counter of its own, or none).
- **Control:** how the player says preview start / stop, and whether the
  mixer must have LINK CUE switched on for the player to send at all
  (the player may grey out Touch Cue otherwise).
- **Whether the emulator can show it:** cdj3k-emu runs players only; there
  is no mixer emulator, so the first capture likely needs a real
  CDJ-3000 and a LINK CUE mixer on a switch with port mirroring (or the
  emulator's QMP pcap recipe, `cdj3000-browses-opendeck` memory, with a
  real mixer bridged in).

Clean-room rule as elsewhere: learn the protocol from captures of the
units talking to each other, never from firmware.

## 4. Build plan

Each step is useful on its own.

1. **A preview voice in the engine.** A second, light player on the deck
   (no stretch needed, or the cheap WSOLA engine) that plays from a touched
   point while the main voice carries on. Test: main voice playing, touch
   the overview at 2:00, the preview voice's position starts at 2:00 and
   the main output samples are bit-identical to a run without the touch.
2. **Touch Cue and Touch Preview on screen.** Touch the overview while
   playing (CDJ-3000 skin), and the preview column in the browse list.
   Test: event in (touch at x) → preview voice at the matching position;
   release → preview voice stopped.
3. **Local cue output.** The preview voice out of a second output pair on
   the sound card (the AES67 doc's "headphones beside the network one").
   Works with any mixer, no protocol needed.
4. **Over Overlink to Overdeck.** The preview voice as a second AES67 stream
   tagged as preview, landing on Overdeck's cue bus. Our own protocol, so
   it can be built before the capture. See the Overlink TODO in
   `overlink.md` §12.
5. **LINK CUE to a Pioneer mixer.** After the capture (§3): send the
   preview voice in the mixer's format. Test against a recorded session:
   replay the captured mixer side, check our packets match the player's in
   format and timing.
6. **Overdeck as a LINK CUE mixer.** Overdeck receives a real CDJ-3000's
   Touch Cue onto its cue bus. Needs step 5's knowledge from the other
   side.

## 5. Not in scope

- A mixer in OpenDeck: the cue bus lives in the mixer (a DJM or Overdeck).
  OpenDeck is deck-only and only sends.
