# The R36 handheld as a platform

What Dan's unit is, what its OS does and doesn't do, and how to get a root
shell on it in one step. Found out the hard way on 2026-12-07; written down
so nobody has to do it again.

## Getting a shell (the short version)

1. Copy `ports/opendeck/dev/UsbLink.sh` (in the release zip, not a menu
   entry by default: it gives anyone with a cable a root shell) to
   `ports_scripts/` (EmuELEC) or `ports/` (ArkOS), and restart the menu.
2. Cable from the handheld's **OTG** port to the computer (a USB-C *data*
   cable). Open **USB Link** from the menu; it returns to the menu at once
   and stays up until power-off.
3. On the computer, once: give its end of the cable an address.

       nmcli con add type ethernet ifname enx020dec000001 con-name r36-usb \
         ipv4.method manual ipv4.addresses 10.55.0.1/24 ipv4.never-default yes ipv6.method ignore

   (`enx020dec000001` is fixed: USB Link sets the MAC addresses.)
4. Run commands, as root:

       deploy/r36/r36sh.py 'dmesg | tail'
       deploy/r36/r36sh.py --put target/r36/aarch64-unknown-linux-gnu/release/opendeck-stripped \
                                 /storage/roms/ports/opendeck/opendeck

`r36sh.py` waits (15 s) for the handheld to dial in, runs the command,
prints the output. The handheld dials `10.55.0.1:4444` every 2 s, plus any
address in `ports/opendeck/dial-hosts.txt` (one a line: this computer's LAN
address, for when the handheld is on the network instead of the cable; then
`R36SH_HOST=<that address> deploy/r36/r36sh.py …`).

Everything USB Link tried is in `ports/opendeck/usblink.txt`; the dial-out's
errors in `dial.txt`.

## Staying connected without the cable (network)

The port is a device (the cable to the computer) *or* a host (a hub with
USB Ethernet / a Wi-Fi dongle, audio, MIDI): a hub can't do both. For a
shell over the network, a boot service is installed on the handheld:

- `/storage/.config/system.d/opendeck-remote.service` (enabled; EmuELEC
  starts units there at boot) runs `ports/opendeck/remote.sh`: the port as a
  host unless USB Link is up, and a root shell that dials each address in
  `ports/opendeck/dial-hosts.txt` on port 4444, every 3 s.
- On the computer: `R36SH_HOST=<its LAN address> deploy/r36/r36sh.py 'cmd'`.
  Give the computer a fixed address (a DHCP reservation): the handheld dials
  that number.
- Installing it (once, over the USB shell): `deploy/r36/r36sh.py
  --install-remote <computer's LAN address>`. It puts `remote.sh`, the
  service, the USB Ethernet modules (`target/r36-kmod/out`, below) and
  `dial-hosts.txt` on the handheld and enables the service.
- **More than one handheld:** each dials its own port, so a command can't
  land on the wrong one. Give the second `--install-remote <address>
  --dial-port 4446` (a third 4448: the next number up carries `--put`'s
  file), then `R36SH_HOST=<address> R36SH_PORT=4446 deploy/r36/r36sh.py …`.
  Without `dial-port` a unit uses 4444. `deploy/r36/test_two_units.sh`
  checks this with two fake units.

There is no SSH server on this EmuELEC build (`ee_ssh.enabled=1` in its
config, no sshd), which is why it dials out.

## The unit

| | |
|---|---|
| SoC | Rockchip RK3326, 4× Cortex-A35 (`/proc/cpuinfo` part 0xd04), Mali-G31 |
| Board string | `Rockchip rk3326 evb lpddr3 v12 board for linux` |
| Display | 720×720, KMSDRM (`/dev/dri/card0`), Mali via `/dev/mali0` |
| Sound | RK817 codec (`rockchip-rk817`), card 0 |
| Pad | SDL sees it as `play_joystick` |
| Storage | internal eMMC `mmcblk0` (3.9 GB: EmuELEC; `/storage` = p5, 1.1 GB) and the card `mmcblk2` (one FAT partition, `EEROMS`, mounted as `/storage/roms`) |
| Wi-Fi | **none fitted**: the device tree has the SDIO Wi-Fi slot (`sdio-pwrseq`, `wireless-bluetooth`) and the kernel probes it (`mmc1`), but nothing answers: no `wlan`, no `ieee80211` phy, no SDIO device. The scan is empty. USB dongles work once the port is a host: drivers for MediaTek `mt7601u`, `mt76x0u`, `mt76x2u`, `mt7663u`, firmware for Realtek `rtlwifi` / `rtw88`; connman, `wpa_supplicant`, `iw` |
| USB Ethernet | Built in: Realtek RTL8152 / RTL8153 only. **Added as modules** (below): ASIX AX88179 (A/B), CDC Ethernet, CDC NCM. With them Dan's AX88179B adapter came up as `eth0` and connman got an address. |

Dan's card reports exactly 50 GiB while its partition was made for a "64 GB"
card (the partition runs past the end): likely a fake-capacity card. Don't
trust anything stored past 50 GiB on it.

## The OS: EmuELEC 4.7 (Nexus nightly), not ArkOS

LibreELEC-based. Kernel 5.10.160, glibc 2.36, SDL 2.28.5, systemd. The
OpenDeck binary (glibc ≥ 2.30) runs on its own libraries.

What bit us, in the order it did:

- **The menu has no Ports entry for `ports/`.** Launchers go in
  `roms/ports_scripts/`; `OpenDeck.sh` finds its `opendeck/` folder from
  either place.
- **Everything runs as root.** No rooting needed.
- **A port's leftover processes are killed when it returns to the menu.**
  Anything that must outlive the script goes through `systemd-run --unit=…`.
- **No `setsid`** at all (busybox built without it).
- **bash crashes (SIGSEGV)** run interactively (`bash -i`) or reading commands
  from stdin. `bash -c '…'` is fine. The dial-out shell uses bash only for
  `/dev/tcp`, then hands the socket to busybox `sh`.
- **The OTG port is left in device (peripheral) mode**, so nothing plugged
  into it (Ethernet adapter, keyboard, Wi-Fi dongle, USB audio) is ever seen.
  The switch:

      /sys/devices/platform/ff2c0000.syscon/ff2c0000.syscon:usb2-phy@100/otg_mode

  `host` or `peripheral`. `OpenDeck.sh` sets `host` at start unless USB Link
  is up (a gadget bound); USB Link sets `peripheral`. One or the other: the
  port is a host *or* the cable to the computer.
- **USB gadget: RNDIS only** for networking (no NCM / ECM / EEM in this
  kernel); ACM serial, mass storage, FunctionFS and UVC are there too.
  RNDIS works with Linux and macOS hosts as is.
- **Host mode works and the port supplies 5 V** (`otg_switch: supplied by
  boost`). A *powered* OTG Y-cable made enumeration fail (`device descriptor
  read/64, error -71`, the device seen as full-speed); the same adapter
  plugged in directly came up at high speed. Use a hub with its own supply,
  not a cable that feeds 5 V into the port.
- **A powered 7-port hub (`0a05:7211`, three 4-port hubs inside) came up
  at full speed too** (2026-12-21): `usb 1-1: new full-speed USB device`
  for the hub itself, so everything behind it ran at 12 Mbit/s. The
  Traktor S2 MK2 is high-speed only: it enumerated (`17cc:1320`) but with
  `config 0 descriptor??` and no HID interface, so OpenDeck never saw it;
  the AX88179 behind it logged `Failed to write reg ... -32` before coming
  up. The S2 plugged straight into the port works. Whatever sits between
  the port and the S2 must come up at high speed (`new high-speed USB
  device` in dmesg).
- `zed_gadget.service` is not a USB gadget: it is a low-battery watcher
  (powers off below 3.4 V when not charging).
- ModemManager on the computer probes the ACM serial port for a while after
  each plug-in (it is "busy"); the network shell doesn't care.

## Building kernel modules it lacks

The kernel (`5.10.160-ge8de3988c23f-dirty`) is a vendor build from
Rockchip's SDK; that commit isn't public. It has **no module signing and no
symbol versioning**, so a module only has to carry the same version string,
and the structs have to match. Rockchip's public `develop-5.10` at its last
5.10.160 commit (`c575feaee97f`, 2023-11-07), configured with the device's
own `/proc/config.gz`, matches: a rebuilt `mt7601u.ko` uses exactly the
same 211 struct offsets as the device's copy.

    git -C target/r36-kmod/linux fetch --depth 1 https://github.com/rockchip-linux/kernel c575feaee97f3c3f0d29ec8e5e4948e08f56cd61
    # target/r36-kmod/config  ← the device's: deploy/r36/r36sh.py 'zcat /proc/config.gz | openssl base64 -A'
    docker run --rm -v $PWD/target/r36-kmod:/k opendeck-cross-r36 sh -c \
      'apt-get -qq update; apt-get -qq install -y flex bison bc libssl-dev libelf-dev python3 python-is-python3; sh /k/build.sh'

`deploy/r36/kmod/build.sh` (copy it to `target/r36-kmod/`) builds `usbnet`,
`ax88179_178a`, `cdc_ether`, `cdc_ncm`, `asix` and the `mt7601u` check
module into `out/`. On the handheld they live in `/storage/opendeck-kmod/`;
`remote.sh` loads them at boot. Other drivers the same way: add them to
build.sh's `scripts/config` line.

## USB audio and MIDI

Both built into the kernel: `CONFIG_SND_USB_AUDIO=y`, raw MIDI and the ALSA
sequencer (`/dev/snd/seq` is there), which OpenDeck's MIDI controllers use.
They need the port in host mode (`OpenDeck.sh` sets it) and, for more than
one device or with the network, a **powered** hub: the OTG port gives little
current. Choose them in files on the card, next to the binary:

- `ports/opendeck/settings.env`: any `OPENDECK_*` line, e.g.
  `OPENDECK_AUDIO_DEVICE=Scarlett` (`settings.env.example` lists the useful ones);
- `ports/opendeck/controllers.toml`: MIDI controllers.

`diag.txt` lists the sound cards and MIDI clients it saw at launch.

## Updating without the card reader

With the shell up: `deploy/r36/r36sh.py --put <file> <path on the handheld>`
copies a file and checks its MD5 (there is no `base64` tool on the
handheld; `openssl` decodes). The card is `/storage/roms`.

## Files the launcher leaves on the card

In `ports/opendeck/`, every launch:

- `diag.txt`: board, OS, libraries, display, sound, input, USB devices and
  drivers, network, memory, the binary's version.
- `dmesg.txt`: the kernel log.
- `log.txt`: OpenDeck's own log (frame rate, CPU per thread, underruns).
- `usb-update.txt`: when a USB stick with an `OpenDeck/` folder updated it.

## Performance notes (first runs)

- Idle UI was a whole A35 core (60 fps flat out, the other deck's waveform
  re-rasterised on the CPU each frame). `OPENDECK_IDLE_FPS=10` plus the
  cached peer texture: 12.6 %.
- Loading two tracks takes ~2 cores for a while (decode + analysis) and
  starved the audio thread (dropouts). Open: run the loader at low priority.

## Measurements: TrimUI Brick (the same aarch64 build), 2026-12-16

The Brick (Allwinner A133P, 4 × Cortex-A53 up to 2.0 GHz, `ondemand`
governor idling at 600 MHz, 1 GB) runs this port's binary with its own
launcher (`deploy/trimui/`). About a Pi 3; roughly half a Pi 4 per core.

### Key lock, CPU per deck

`rt_budget` (`crates/app/examples/rt_budget.rs`, cross-built with
`deploy/pi/cross/build.sh r36 --example rt_budget`), a 44.1 kHz breaks
track, one deck at +8 %, one thread. Load = CPU seconds per second of
audio (1.0 = one whole core):

| Engine (`OPENDECK_STRETCH`) | Load | Real time |
|---|---|---|
| `wsola` | 0.012 | yes |
| `bungee` | 0.107 | yes |
| `r2` (Rubber Band R2) | 0.381 | yes |
| `r3-short` (R3, short window) | 0.355 | yes: **the Brick's default** |
| `rubberband` (R3) | 1.262 | **no** |

Each deck runs its stretcher on its own thread, so two decks on R3 short
take ~0.7 of the four cores. Full R3 cannot run even one deck.

### Key lock, beat placement

The deck's click test (`audio::heard_accounting_tests`, run per engine with
`OPENDECK_STRETCH=<engine>`, on a desktop: placement is the engine's, not
the CPU's): how far each click comes out from where the deck says it is, at
+5 %. One click near −10 ms in every engine is the test's own straddle.

| Engine | Clicks at +5 % |
|---|---|
| R3 | +0.2..+0.3 ms |
| R3 short | −0.5..−0.6 ms, spread 0.05 |
| Bungee | 0.0..+0.1 ms |
| WSOLA | ±0.7 ms, a slow sawtooth over ~2 s |
| R2 | 0 to −10 ms, irregular: not for SYNC |

### Wi-Fi: Link beat delivery

200 pings from a wired desktop to the Brick (2.4 GHz, −39 dBm, 121 Mbit/s;
the Brick also runs a hotspot, `wlan1`, on the same radio):

| `iw dev wlan0 ... power_save` | median | p90 | p99 | mean | max |
|---|---|---|---|---|---|
| on (TrimUI's default) | 36 ms | 195 ms | 243 ms | 71 ms | 327 ms |
| off (the launcher sets it) | 3.9 ms | 10.8 ms | 111 ms | 8.3 ms | 115 ms |

Beat packets carry no send time, so every ms of that is timing error a
synced deck has to filter out. The launcher turns power save off while the
deck runs, again every 30 s (a reconnect turns it back on), and restores it
on quit (`OPENDECK_WIFI_POWERSAVE=keep` leaves it). A USB-ethernet dongle is
better still.

The follower's beat filter (`MasterBeats`) in the Wi-Fi test model
(20 ms + 0..40 ms jitter + 102 ms beacon bursts), a master wobbling ±0.4 %
as a DVS record does: raw arrivals ~92 ms late, wandering 131 ms; filtered
before the fix (it started over on every 0.05 % tempo change) ~80 ms late,
wandering 130; after, ~27 ms late, wandering 11.

### Running load

From the deck's own CPU meter, two decks, WSOLA, before R3 short:
- the main thread (drawing the screen) 60-80 % of a core while playing;
- the ALSA output callback ~35 % (the plug's format conversion and the
  4-channel dmix both run in it);
- the DVS input ~2 %.
The screen managed 11-20 fps: the governor sat at 600 MHz-1.2 GHz.

### Sleep

The Brick suspends with the deck running (an 8-hour gap in one log); on
wake every ALSA stream fails (`POLLERR`) and Wi-Fi is gone, which looks like
"drops off the network". Its DHCP address can change on the way back
(.59 → .55 here): find it by MAC (`ip neigh`).

What suspends it is TrimUI's `keymon`: after `dimtime` (`/mnt/UDISK/system.json`,
300 s) without a button press it dims, turns the LCD off and runs
`echo mem > /sys/power/state`. A set run from a turntable or SYNC presses no
buttons. keymon skips this while `/tmp/stay_awake` exists, so the launcher
creates it for the run and removes it after (only if it made it).

### SYNC against an XDJ-1000MK2 (factory firmware), 2026-12-16

The Brick following a wired XDJ over Wi-Fi (power save off), R3 short, the
deck's own per-beat phase log (`RUST_LOG=info,opendeck_app::prodj=debug`,
"ProDJ sync: beat phase"), same track on both, XDJ at +1.75 %, 282 beats:

| | |
|---|---|
| between dropouts | median 2.3 ms, 90 % within 6.1 ms; beat-to-beat step ~3 ms (packet jitter, no slide) |
| after each underrun | 16-19 ms behind (82 ms at the start of play), pulled back in 4-7 beats |
| underruns | 4 in 3 min with the default 93 ms ring |

The slide-and-correct after each underrun is the "sawtooth" heard against
the XDJ. Each one came with the output asking for 4 064 frames at once
(ALSA after a late wake), more than the default ring had ready: the Pi's
bug (`docs/bugfixes/pi-usb-audio-dropouts.md`), the same cure, a longer
ring. First as a launcher setting (`OPENDECK_RING_MS=160`); now in the
engine for every platform: the default ring has 300 ms of room and fills to
twice the output's largest request (`audio::RING_ROOM_S`, tested with a
stand-in device taking 4 064 frames every 85 ms).

With the 160 ms ring (another track, XDJ at +1.75 % then +2.65 %, 303
steady beats over 141 s): **no underrun after the start of play** (was 4 in
3 min); median 1.9 ms, 90 % within 5.1 ms, 99 % within 9.7 ms, worst 17.6 ms,
mean +0.06 ms, beat-to-beat step 2.3 ms. One open event: as the XDJ's pitch
moved +1.75 → +2.65 %, the Brick read 158 ms ahead and took ~12 beats to
come back. That was not the fader. The Brick's output thread now and then
wakes with the dmix all but empty (0.7 ms left of its 4 064 frames) and
fills all of it ("4064-frame buffers" in the log; not an ALSA restart): ~23
times in 3 min, twice in a row there. Each did two things to SYNC:

- nothing left the ring while the thread was late, so the deck's playhead
  stood still while the sound went on, then jumped by what it had missed;
- the late callback's short lead made the card's latency read 43 ms
  instead of 64 (lead plus half *this* buffer).

SYNC heard both as the deck slipping and corrected it. Fixed in the engine
for every platform: the output says when the ring's next frame is heard and
the deck counts the card's share down at real time (`audio::InFlight`).
Test `a_late_output_thread_does_not_move_the_heard_position`, a stand-in for
this dmix with every fifth wake late, through a click track: the heard
position was 13 ms off typically and 64 ms at worst; now 0.02 ms typically
and within ~1 ms, Link's estimate within 0.1 ms.

Why the thread wakes late: TrimUI's dmix (`/etc/asound.conf`, the codec in
2 048-frame periods, 8 192 buffer) now and then lets its client sleep
through one period. `examples/alsa_wakes`, playing silence with the deck
not running (MainUI holds the same dmix), 90-120 s each:

| stream buffer (`OPENDECK_AUDIO_PERIOD`) | wakes with < 5 ms left | lead normally |
|---|---|---|
| cpal default (4 096 here) | 3.3-2.7 a minute | 42.7 ms |
| 4 096 | 6.7 a minute | 42.7 ms |
| **6 144** (three dmix periods) | **0** | 85.3 ms |
| 8 192 | 0 | 128 ms |

The missed wake happens with every buffer (the 4 064-frame callbacks are
there in each run); only the margin left changes. Not load, heat, RT
throttling or hotplug. The launcher asks for 6 144 on the built-in output:
a missed wake leaves 42 ms, for ~43 ms more from PLAY to sound (SYNC counts
the card, so it is not moved).

### PLAY from a cue

CUE resets the stretcher and empties the ring. On the Brick, R3 short then
had to make the first two dmix periods (85 ms) from a standing start at
PLAY: a burst of underruns, and a synced deck starting ~80 ms off. A paused
deck now makes the cue's sound ahead of PLAY (test
`play_from_a_cue_is_heard_on_the_first_buffer`).

Recording both decks on the MAYA does not work with a loud track: the XDJ's
fixed line out clipped 24-38 % of the samples. A quiet click track on both
does (`tools/deckbench/sync_track.py`, analysed and exported to the XDJ's
stick with rekordbox): `tools/deckbench/two_deck_clicks.py` compares the two
click by click. With every fix in, the Brick against the XDJ at +0.80 %, 5
minutes: all 645 beats within 2.3 ms of a constant +9.5 ms, beat to beat
0.18 ms, no underruns. The whole investigation:
`docs/bugfixes/handheld-sync-sawtooth.md`.
