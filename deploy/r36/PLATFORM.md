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
address in `/storage/opendeck-remote/dial-hosts.txt` (one a line: this computer's LAN
address, for when the handheld is on the network instead of the cable; then
`R36SH_HOST=<that address> deploy/r36/r36sh.py …`).

Everything USB Link tried is in `ports/opendeck/usblink.txt`; the dial-out's
errors in `dial.txt`.

## Staying connected without the cable (network)

The port is a device (the cable to the computer) *or* a host (a hub with
USB Ethernet / a Wi-Fi dongle, audio, MIDI): a hub can't do both. For a
shell over the network, a boot service is installed on the handheld:

- `/storage/.config/system.d/opendeck-remote.service` (enabled; EmuELEC
  starts units there at boot) runs `/storage/opendeck-remote/remote.sh`: the
  port as a host unless USB Link is up, and a root shell that dials each
  address in `dial-hosts.txt` beside it on port 4444, every 3 s. It is all on
  internal storage, not the ROMs card, so the shell still comes up with the
  card read-only, broken or out (EmuELEC remounts a FAT card with errors
  read-only). An older install ran it from `ports/opendeck/`; running
  `--install-remote` again moves it.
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
