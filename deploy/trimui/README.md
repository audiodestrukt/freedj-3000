# OpenDeck on TrimUI handhelds

For the TrimUI Brick (and Brick Pro, Smart Pro) on their stock firmware.
The Brick: Allwinner A133P, four Cortex-A53s, 1024x768; the others are
expected to run the same aarch64 build (the screen size comes from SDL)
but are untried. Same aarch64 build as the R36
(`deploy/pi/cross/build.sh r36`), its own launcher.

## Install

```sh
deploy/pi/cross/build.sh r36
deploy/trimui/package.sh                 # → target/trimui/opendeck-trimui.zip
```

Unzip onto the card's root (it holds `Apps/` and `Roms/`), merging. Music
goes in `/mnt/SDCARD/Music` (or `Apps/OpenDeck/music`). It appears in the
Apps menu as OpenDeck (and under Ports, where a setup has one). Releases
carry the zip as `OpenDeck-<version>-trimui.zip`.

## What it runs

Two decks (`--deck-b`), the first two tracks of the music folder on them,
both waveforms on the screen (`OPENDECK_FLIP_VIEW=waveforms`). L1 / the
left-stick click flips which deck the controls drive.

With a 4-output USB interface whose name contains `maya` (or
`OPENDECK_OUT_DEVICE` in `settings.env`): deck A on outputs 1-2, deck B on
3-4, for a real mixer. Each deck opens its own stream and a bare ALSA `hw:`
device takes only one, so `launch.sh` writes `~/.asoundrc` (in the port
folder) with a dmix of all four outputs, `opendeck4`, and both decks play
into it (`--audio-channels 1-2`, `--audio-channels-b 3-4`). Without one,
both decks play out of the built-in output.

The pad: TrimUI's input daemon presents it as an Xbox 360 controller; the
buttons are the R36's (deploy/r36/README.md): START = MENU (DVS is there),
SELECT (the middle gray button) + START quits, L1 flips decks. Loops: the
two green buttons are LOOP IN / LOOP OUT (read from the input device
directly, `OPENDECK_EVDEV_KEYS`: SDL never reports them), and SELECT + L2 /
R2 (LOOP IN / OUT), SELECT + Y (RELOOP / EXIT), SELECT + X (a 4-beat loop).
The display: TrimUI's own SDL in `/usr/trimui/lib` (it has the display
driver); the bundled glibc and SDL in `lib/` are a fallback only.

`settings.env`, one `OPENDECK_*` line each, overrides the launcher:
`OPENDECK_DECKS=1`, `OPENDECK_STRETCH=bungee`, `OPENDECK_OUT_DEVICE=...`.

The built-in output gets a 6 144-frame buffer (`OPENDECK_AUDIO_PERIOD`):
TrimUI's dmix now and then lets the output thread sleep through one of its
42.7 ms periods, and a smaller buffer was then all but empty.

Key lock runs Rubber Band R3 with its short window (`r3-short`). Measured
on a Brick, one deck at +8 %: WSOLA 0.012 of a core, Bungee 0.11, R2 0.38,
R3 short 0.36, full R3 1.26 (too slow). `bungee` and `wsola` are the
lighter choices. All the Brick's measurements (CPU per engine, beat placement,
Wi-Fi delivery with power save on and off, running load):
`deploy/r36/PLATFORM.md`, "Measurements: TrimUI Brick".

The handheld does not sleep while the deck runs (the launcher holds TrimUI's
`/tmp/stay_awake`; otherwise it suspends after 5 minutes without a button press).

Wi-Fi power save is turned off while the deck runs and put back after:
with it on, the Brick's radio dozes between beacons and Link beats arrive
up to ~300 ms late, so SYNC against an XDJ wanders. `OPENDECK_WIFI_POWERSAVE=keep`
leaves it alone. For sync, a wired USB-ethernet dongle is better still.

Every launch writes `diag.txt` (board, libraries, sound cards and their
formats, pad, network, the audio devices OpenDeck sees) and `log.txt`.

## Development shell

Stock TrimUI runs no SSH server. `package.sh --dial <this computer's IP>`
adds `dial` (a static binary, `dial.c`) and `dial-hosts.txt`: every launch
starts it, and it calls that computer on port 4448 every 3 s with a root
shell, until the handheld reboots. On the computer:

```sh
export R36SH_HOST=<this computer's IP> R36SH_PORT=4448 R36SH_GET=/mnt/SDCARD/Apps/OpenDeck/dial
deploy/r36/r36sh.py 'cat /mnt/SDCARD/Apps/OpenDeck/diag.txt'
deploy/r36/r36sh.py --put target/r36/aarch64-unknown-linux-gnu/release/opendeck-stripped \
    /mnt/SDCARD/Apps/OpenDeck/opendeck
```

Whoever answers on that port gets root, so only on a trusted network, and
never in a build for anyone else.
