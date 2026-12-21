#!/bin/bash
# OpenDeck on a handheld (R36S, R36 Ultra and kin; ArkOS, EmuELEC and
# similar), launched from the Ports menu: EmulationStation runs any script in
# ports/.  Goes in ports/ next to the opendeck/ folder that holds the binary
# (deploy/r36/package.sh makes both).  PortMaster is used when present, not
# needed.
#
# Every launch writes opendeck/diag.txt (the board, the OS, its libraries,
# the pad) and opendeck/log.txt (the deck's own log), so a launch that fails
# can be read back off the card.
#
# Music: ports/opendeck/music/, or /roms/music (/storage/roms/music) if that
# exists.

# Next to this script (ArkOS: ports/), or in ports/ when the menu runs it
# from ports_scripts/ (EmuELEC).
here="$(cd "$(dirname "$0")" && pwd)"
for d in "$here/opendeck" "$here/../ports/opendeck" /storage/roms/ports/opendeck /roms/ports/opendeck; do
  [ -f "$d/opendeck" ] && { GAMEDIR="$(cd "$d" && pwd)"; break; }
done
cd "$GAMEDIR" || exit 1
mkdir -p music

# ── The OTG port as a host (USB Ethernet, audio, MIDI, keyboards) ────────────
# EmuELEC leaves the RK3326's OTG port in device mode, where nothing plugged
# into it is seen.  Host mode, unless USB Link has made it a device.
# Only when it isn't a host already: writing "host" again resets the port,
# and whatever is on it (the USB Ethernet adapter, the S2) drops off and comes
# back later or not at all.  Every OpenDeck start took the R36 off the
# network that way (2026-12-21); remote.sh has set host mode at boot anyway.
if [ -z "$(cat /sys/kernel/config/usb_gadget/*/UDC 2>/dev/null)" ]; then
  switched=""
  for m in /sys/devices/platform/*/*usb2-phy*/otg_mode /sys/devices/platform/*usb*/otg_mode; do
    [ -e "$m" ] || continue
    grep -qx host "$m" 2>/dev/null && continue
    echo host > "$m" 2>/dev/null && switched=1
  done
  [ -n "$switched" ] && sleep 2   # the port's devices enumerate
fi

# ── Updates from a USB stick (no card swap) ──────────────────────────────────
# A stick in the OTG port with an OpenDeck/ folder: OpenDeck/opendeck (a new
# build) replaces this one, OpenDeck/OpenDeck.sh this launcher (next launch),
# OpenDeck/music/ is added to the music folder.  The stick is left as it is.
for m in /var/media/* /media/* /mnt/* /run/media/*/*; do
  u="$m/OpenDeck"; [ -d "$u" ] || continue
  [ -f "$u/opendeck" ] && cp "$u/opendeck" ./opendeck.new && mv ./opendeck.new ./opendeck && chmod +x ./opendeck 2>/dev/null
  [ -f "$u/OpenDeck.sh" ] && for d in "$here" "$GAMEDIR/../../ports_scripts" "$GAMEDIR/.."; do [ -f "$d/OpenDeck.sh" ] && cp "$u/OpenDeck.sh" "$d/OpenDeck.sh"; done
  [ -d "$u/music" ] && cp -rn "$u/music/." ./music/ 2>/dev/null
  echo "updated from $u: $(ls "$u" | tr '\n' ' ')" > usb-update.txt
  sync; break
done

# ── What this device is (read back from the card when something fails) ──────
{
  echo "== $(date) =="
  uname -a
  cat /proc/device-tree/model 2>/dev/null; echo
  grep -m3 -iE 'hardware|model name|^cpu part' /proc/cpuinfo
  grep -E '^(NAME|VERSION|PRETTY_NAME)=' /etc/os-release 2>/dev/null
  echo "-- loader / libraries"
  ls /lib/ld-linux* /lib64/ld-linux* /usr/lib/ld-linux* 2>/dev/null
  (ldd --version 2>&1 || /lib/libc.so.6 2>&1) | head -1
  ls /usr/lib/libSDL2* /usr/lib/aarch64-linux-gnu/libSDL2* /usr/lib64/libSDL2* 2>/dev/null
  echo "-- display"
  ls /dev/dri /dev/fb* /dev/mali* 2>/dev/null | tr '\n' ' '; echo
  cat /sys/class/graphics/fb0/virtual_size 2>/dev/null
  echo "-- sound"
  cat /proc/asound/cards 2>/dev/null
  ls -la /dev/snd 2>/dev/null
  lsmod 2>/dev/null | grep -iE '^snd_(usb|seq|rawmidi)'
  echo "-- input"
  grep -E '^N: ' /proc/bus/input/devices 2>/dev/null
  echo "-- usb devices"
  for d in /sys/bus/usb/devices/*; do [ -f "$d/idVendor" ] && echo "$(basename $d) $(cat $d/idVendor):$(cat $d/idProduct) $(cat $d/product 2>/dev/null) driver=$(basename $(readlink $d/*/driver 2>/dev/null | head -1) 2>/dev/null)"; done
  cat /sys/class/udc/*/state /sys/devices/platform/*usb*/*/mode 2>/dev/null
  echo "-- network"
  ip -br addr 2>/dev/null || ifconfig -a 2>/dev/null
  cat /sys/bus/usb/devices/*/product 2>/dev/null | sort | uniq -c
  connmanctl services 2>/dev/null
  dmesg 2>/dev/null | grep -iE 'usb [0-9]|cdc|r8152|ax88|asix|rndis|eth[0-9]|enx|link (is )?up' | tail -15
  lsmod 2>/dev/null | grep -iE 'cdc|r8152|ax88|asix|usbnet'
  echo "-- memory"
  free -m 2>/dev/null
  echo "-- the binary"
  ./opendeck --version 2>&1 | head -3
  [ -x lib/ld-linux-aarch64.so.1 ] && lib/ld-linux-aarch64.so.1 --library-path lib ./opendeck --version 2>&1 | head -3
} > diag.txt 2>&1
dmesg > dmesg.txt 2>&1

# ── PortMaster's per-device setup, when it is installed ─────────────────────
XDG_DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
for c in /opt/system/Tools/PortMaster /opt/tools/PortMaster "$XDG_DATA_HOME/PortMaster" /roms/ports/PortMaster /storage/roms/ports/PortMaster; do
  [ -f "$c/control.txt" ] && { controlfolder=$c; source "$c/control.txt"; get_controls; break; }
done

# ── The pad ──────────────────────────────────────────────────────────────────
# PortMaster's mapping, else the OS's controller database, else our own copy
# of the RK3326 handhelds' lines (from ArkOS 2.0, Nintendo layout).
if [ -z "$sdl_controllerconfig" ]; then
  for db in /storage/.config/SDL-GameControllerDB/gamecontrollerdb.txt /usr/config/SDL-GameControllerDB/gamecontrollerdb.txt; do
    [ -f "$db" ] && { export SDL_GAMECONTROLLERCONFIG_FILE="$db"; break; }
  done
  sdl_controllerconfig="190000004b4800000111000000010000,retrogame_joypad,a:b1,b:b0,x:b2,y:b3,back:b8,start:b9,rightstick:b12,leftstick:b11,dpleft:b15,dpdown:b14,dpright:b16,dpup:b13,leftshoulder:b4,lefttrigger:b6,rightshoulder:b5,righttrigger:b7,leftx:a0,lefty:a1,rightx:a2,righty:a3,platform:Linux,
190000004b4800000011000000010000,GO-Super Gamepad,x:b2,a:b1,b:b0,y:b3,back:b12,start:b13,dpleft:b10,dpdown:b9,dpright:b11,dpup:b8,leftshoulder:b4,lefttrigger:b6,rightshoulder:b5,righttrigger:b7,leftstick:b14,rightstick:b15,leftx:a0,lefty:a1,rightx:a2,righty:a3,platform:Linux,"
fi
export SDL_GAMECONTROLLERCONFIG="$sdl_controllerconfig"
export HOME="$GAMEDIR"                       # settings + analysis cache stay in the port folder

export OPENDECK_RENDERER=sdl                 # SDL's renderer on the GPU; no Vulkan on these boards
export OPENDECK_FULLSCREEN=1
export OPENDECK_BARE_SCREEN=1                # the deck's screen only: the controls are the pad
export OPENDECK_HIDE_CURSOR=1
export OPENDECK_STRETCH=wsola                # four Cortex-A35s: the light stretcher
export OPENDECK_DVS=off
export OPENDECK_MLOCK=0                      # 1 GB of RAM: don't pin the whole process
export OPENDECK_IDLE_FPS=10                  # nothing moving: 10 frames a second, not 60 (one A35 core drew 60 flat out)
export OPENDECK_LAUNCH_STREAM=1              # launch tracks load like BROWSE: playable in seconds
export OPENDECK_SAMPLE_RATE=${OPENDECK_SAMPLE_RATE:-48000}   # the device at 48 kHz: 48 kHz files load without resampling (settings.env to change)
export OPENDECK_LINK_SEND=1                  # a deck on DJ Link sends its status and beats, as a CDJ does
export OPENDECK_AUTOPLAY=0                   # parked at the cue, as a CDJ after LOAD
for m in /roms/music /storage/roms/music "$GAMEDIR/music"; do
  [ -d "$m" ] && { export OPENDECK_MUSIC="$m"; break; }
done

# ── Your settings (no keyboard on a handheld: a file on the card) ────────────
# opendeck/controllers.toml: MIDI controllers (docs: control surfaces).
# opendeck/settings.env: any OPENDECK_* setting, one a line, e.g.
#   OPENDECK_AUDIO_DEVICE=Scarlett        a USB interface instead of the jack
#   OPENDECK_LINK_IFACE=eth0              DJ Link on one interface
#   OPENDECK_STRETCH=bungee               a better stretcher, if the CPU allows
[ -f controllers.toml ] && export OPENDECK_CONTROLLERS="$GAMEDIR/controllers.toml"
if [ -f settings.env ]; then
  set -a; . ./settings.env; set +a
  echo "-- settings.env: $(grep -v '^#' settings.env | grep . | tr '\n' ' ')" >> diag.txt
fi
echo "-- sound cards"  >> diag.txt; cat /proc/asound/cards >> diag.txt 2>&1
echo "-- MIDI"         >> diag.txt; cat /proc/asound/seq/clients 2>/dev/null | grep -i client >> diag.txt

# ── Where it runs from ───────────────────────────────────────────────────────
# A FAT card is often mounted so nothing on it can run: then from a copy in
# /tmp (RAM).  Settings, the cache, music and logs stay on the card.
BIN="$GAMEDIR"
chmod +x opendeck lib/ld-linux-aarch64.so.1 2>/dev/null
if ! ./opendeck --version >/dev/null 2>&1 && ! lib/ld-linux-aarch64.so.1 --library-path lib ./opendeck --version >/dev/null 2>&1; then
  BIN=/tmp/opendeck-run
  rm -rf "$BIN"; mkdir -p "$BIN" && cp -r opendeck lib "$BIN/" && chmod +x "$BIN/opendeck" "$BIN/lib/ld-linux-aarch64.so.1"
  echo "-- running from $BIN (the card can't run programs)" >> diag.txt
  "$BIN/opendeck" --version >> diag.txt 2>&1
  "$BIN/lib/ld-linux-aarch64.so.1" --library-path "$BIN/lib" "$BIN/opendeck" --version >> diag.txt 2>&1
fi

# ── Run: the OS's own libraries first, then the ones bundled in lib/ ─────────
# (a system without a 64-bit glibc, or one too old, runs on ours).  Each video
# driver SDL might need is tried in turn: KMSDRM (ArkOS, ROCKNIX), the Mali
# framebuffer (EmuELEC on Amlogic), then SDL's own pick; the GPU renderer
# first, SDL's software one last.
run() {
  if "$BIN/opendeck" --version >/dev/null 2>&1; then "$BIN/opendeck" "$@"
  else "$BIN/lib/ld-linux-aarch64.so.1" --library-path "$BIN/lib:$BIN/lib/sdl" "$BIN/opendeck" "$@"; fi
}
# Two decks, the first two tracks in the music folder on them (L1 flips);
# OPENDECK_DECKS=1 in settings.env for one deck.
args=()
mapfile -t found < <(find "$OPENDECK_MUSIC" -maxdepth 2 -type f \( -iname '*.mp3' -o -iname '*.flac' -o -iname '*.wav' -o -iname '*.m4a' -o -iname '*.aif*' \) 2>/dev/null | sort | head -2)
[ ${#found[@]} -ge 1 ] && args+=("${found[0]}")
[ ${#found[@]} -ge 2 ] && [ "${OPENDECK_DECKS:-2}" != 1 ] && args+=(--deck-b "${found[1]}")
echo "-- tracks: ${args[*]}" >> diag.txt
: > log.txt
ok=0
if [ -n "$SDL_VIDEODRIVER" ]; then drivers=("$SDL_VIDEODRIVER"); else drivers=(KMSDRM mali auto); fi
for vd in "${drivers[@]}"; do
  if [ "$vd" = auto ]; then unset SDL_VIDEODRIVER; else export SDL_VIDEODRIVER=$vd; fi
  for rd in opengles2 software; do
    echo "== video $vd, renderer $rd ==" >> log.txt
    start=$(date +%s)
    SDL_RENDER_DRIVER=$rd run "${args[@]}" >> log.txt 2>&1
    # Ran for a while: a real session that ended (quit), not a failed start.
    [ $(( $(date +%s) - start )) -gt 10 ] && { ok=1; break 2; }
  done
done
[ $ok = 1 ] || echo "== no video driver worked: see diag.txt ==" >> log.txt
sync

[ -n "$(type -t pm_finish)" ] && pm_finish
printf "\033c" > /dev/tty1 2>/dev/null
