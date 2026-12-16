# OpenDeck on the R36 handhelds


A root shell over the USB cable, and what this hardware and EmuELEC are
like: [PLATFORM.md](PLATFORM.md).

The RK3326 handhelds (R36S 640×480, R36 Ultra 720×720, and the other
clones), on ArkOS, dArkOS, ROCKNIX or a stock image with PortMaster.
Status: **builds; not yet run on a device.**

## Build and install

```sh
deploy/pi/cross/build.sh r36     # aarch64, glibc 2.31, SDL renderer → target/r36/
deploy/r36/package.sh            # → target/r36/opendeck-r36.zip
```

The zip is laid out like the SD card's roms folder (the `ROMS`, `EASYROMS`
or `EEROMS` partition, or `/roms`): unzip it there and it adds
`ports/OpenDeck.sh` and `ports/opendeck/` (ArkOS, dArkOS, ROCKNIX: the
Ports menu) and `ports_scripts/OpenDeck.sh` (EmuELEC, whose Ports menu
lists that folder). Put music in `ports/opendeck/music/` (or `/roms/music`)
and start **OpenDeck** from the Ports menu (on EmuELEC, restart
EmulationStation or the device once so it shows). `ports/opendeck/log.txt`
has the run's log.

`ports/opendeck/dev/` has the development tools, which are not menu
entries: USB Link (a root shell over the USB cable, for anyone with one)
and the network shell service. `PLATFORM.md` says how to use them.

The binary needs glibc ≥ 2.31 (Debian 11 era; `build.sh` prints the exact
floor) and the device's own SDL ≥ 2.0.18 with KMSDRM, which current
PortMaster images have.

## What runs

- The SDL renderer on KMSDRM (no Vulkan on the Mali-G31 images), fullscreen.
- The deck's screen only (`OPENDECK_BARE_SCREEN=1`): the pad is the control
  surface. The whole CDJ-3000 screen sits across the top at the panel's
  width (720×405 on the Ultra, 640×360 on the R36S), and the space below
  shows the other deck (the second layer with `--deck-b`, else a player on
  Link) drawn exactly as the deck's own waveform is, under a header with
  its number, title, time, BPM and pitch. Fullscreen lays out at the
  panel's own pixels (no squeeze, no letterbox).
- WSOLA time-stretching (the light engine; R3 is too heavy for four
  Cortex-A35 cores).
- DJ Link over Wi-Fi, where the image brings Wi-Fi up.

Two decks: add `--deck-b <track>` to the `./opendeck` line in
`OpenDeck.sh` (up to four: `--deck-c`, `--deck-d`). L1 flips to the next
deck, SELECT + L1 to the one before; the
deck you flipped from plays on in the strip above the main waveform and in
the panel. Four whole tracks need about 0.5 GB on a 1 GB unit.

## Buttons

| button | playing screen | lists (BROWSE, MENU, …) |
|---|---|---|
| A | CUE (held = preview) | load / enter |
| B | PLAY / PAUSE | back |
| X | BROWSE (SELECT held: 4-beat loop) | close BROWSE |
| Y | SYNC (SELECT held: RELOOP / EXIT) | SOURCE |
| D-pad ▲ / ▼ | tempo ±1 % | cursor |
| D-pad ◀ / ▶ | jog nudge | back / enter |
| L1 | multi deck: next deck (SELECT held: the one before) | |
| R1 | BEAT JUMP ▶ (SELECT held: change the value) | |
| L2 / R2 | memory cue CALL ◀ / ▶ (SELECT held: LOOP IN / LOOP OUT) | |
| L3 (click the left stick) | BEAT JUMP ◀ | |
| R3 | zoom in (SELECT held: out) | |
| right stick ▲ / ▼ | zoom in / out (held: steps on) | |
| SELECT | SHIFT while held | |
| START | MENU | |
| SELECT + START | quit | |
| left stick ◀▶ | jog: bends the tempo up to ±8 % while tilted; paused, scrubs (1 s of track a second at full tilt) | |

## Before the device: ArkOS in a container

The device's own system can run the build on an x86 box: unpack an ArkOS
image's root partition (`debugfs -R "rdump / rootfs"`), `docker import` it
as an arm64 image (binfmt qemu-user runs it), and run the binary inside with
`SDL_VIDEODRIVER=offscreen` (ArkOS's SDL has no `dummy`). Checked on ArkOS
2.0 (07312025, Ubuntu 19.10, glibc 2.30, SDL 2.30.10): the deck loads,
analyses, plays and draws at 720×720. SDL's software renderer garbles some
glyphs there (E → F); the device draws through GLES.

`examples/rt_budget` is the instrument for what runs in real time: decode,
the three key-lock engines and one HTDemucs stems chunk, each against the
audio it makes, with peak memory. Under qemu only the memory and "it runs"
columns count. ArkOS container, 4 CPUs, 800 MB cap: everything runs; a
stems chunk peaks at 648 MB with the model loaded (fits, but leaves little
next to a playing deck on a 1 GB unit). On the device:

```sh
./rt_budget track.mp3 htdemucs.safetensors      # OPENDECK_RT_SECS=30 by default
```

Expected there, from the Pi measurements (to be replaced by the device's):
WSOLA and Bungee in real time with room, Rubber Band R3 not, and stems at
about a fifth of real time (a background split, not ahead of the playhead).
