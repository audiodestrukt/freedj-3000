#!/bin/sh
# OpenDeck on a TrimUI handheld (Brick, Brick Pro, Smart Pro; stock
# firmware), from the Apps menu (Apps/OpenDeck/config.json) or the Ports
# entry Roms/ports/OpenDeck.sh.  Two decks, the first
# two tracks of the music folder on them; with a 4-output USB interface
# (the MAYA44) deck A plays out of outputs 1-2 and deck B out of 3-4, for a
# real mixer.  Without one, both play out of the built-in output.
#
# POSIX sh: stock TrimUI has busybox, no bash.  Every launch writes
# diag.txt (the board, its libraries, sound cards, pad) and log.txt (the
# deck's log) here, so a failed start can be read back off the card.
#
# settings.env (one OPENDECK_* line each, paths in quotes) overrides anything below, e.g.
#   OPENDECK_DECKS=1                 one deck
#   OPENDECK_OUT_DEVICE=MAYA         the 4-output interface, by part of its name
#   OPENDECK_STRETCH=bungee          the cheaper exact stretcher (wsola: cheapest)

cd "$(dirname "$0")" || exit 1
GAMEDIR="$(pwd)"
mkdir -p music

# ── Development shell (only when dial-hosts.txt exists) ─────────────────────
# Stock TrimUI runs no SSH server: `dial` calls out to each computer in
# dial-hosts.txt instead (R36SH_HOST=<it> R36SH_PORT=<dial-port>
# R36SH_GET=$GAMEDIR/dial deploy/r36/r36sh.py).  Keeps running after the
# deck quits, until the handheld reboots.
if [ -f dial-hosts.txt ] && [ -f dial ]; then
  chmod +x dial 2>/dev/null
  D=dial; ./dial 2>/dev/null; [ $? = 126 ] && { cp dial /tmp/od-dial && chmod +x /tmp/od-dial; D=/tmp/od-dial; }
  if ! [ -f /tmp/od-dial.pid ] || ! kill -0 "$(cat /tmp/od-dial.pid)" 2>/dev/null; then
    [ "$D" = dial ] && D="$GAMEDIR/dial"
    "$D" "$GAMEDIR/dial-hosts.txt" "$(cat dial-port 2>/dev/null || echo 4448)" </dev/null >/dev/null 2>&1 &
    echo $! > /tmp/od-dial.pid
  fi
fi

# ── What this device is ─────────────────────────────────────────────────────
{
  echo "== $(date) =="
  uname -a
  cat /proc/device-tree/model 2>/dev/null; echo
  grep -m3 -iE 'hardware|model name|^cpu part' /proc/cpuinfo
  cat /etc/version /usr/trimui/version 2>/dev/null
  echo "-- loader / libraries"
  ls /lib/ld-linux* /lib64/ld-linux* /usr/lib/ld-linux* 2>/dev/null
  (ldd --version 2>&1 || /lib/libc.so.6 2>&1) | head -1
  ls /usr/lib/libSDL2* /usr/trimui/lib/libSDL2* 2>/dev/null
  echo "-- display"
  ls /dev/dri /dev/fb* /dev/mali* 2>/dev/null | tr '\n' ' '; echo
  cat /sys/class/graphics/fb0/virtual_size 2>/dev/null
  echo "-- sound"
  cat /proc/asound/cards 2>/dev/null
  for s in /proc/asound/card*/stream0; do [ -f "$s" ] && { echo "$s"; sed -n '1,25p' "$s"; }; done
  echo "-- input"
  grep -E '^N: ' /proc/bus/input/devices 2>/dev/null
  echo "-- usb"
  for d in /sys/bus/usb/devices/*; do [ -f "$d/idVendor" ] && echo "$(basename $d) $(cat $d/idVendor):$(cat $d/idProduct) $(cat $d/product 2>/dev/null)"; done
  echo "-- network"
  ip -br addr 2>/dev/null || ifconfig 2>/dev/null
  echo "-- memory"
  free -m 2>/dev/null
  echo "-- shells"
  ls -la /bin/sh /bin/bash 2>/dev/null
} > diag.txt 2>&1

# ── Settings ────────────────────────────────────────────────────────────────
export HOME="$GAMEDIR"                    # settings, cache and ~/.asoundrc stay here
export OPENDECK_RENDERER=sdl              # SDL's renderer on the GPU (no Vulkan)
export OPENDECK_FULLSCREEN=1
export OPENDECK_BARE_SCREEN=1             # the deck's screen only: the pad is the control
export OPENDECK_HIDE_CURSOR=1
# Rubber Band R3 with the short window: 0.36 of a Brick core per deck
# (rt_budget, +8 %), beats as exact as full R3, which needs 1.26 and
# cannot keep up.  Each deck runs on its own core.
export OPENDECK_STRETCH=r3-short
# No OPENDECK_RING_MS: the deck's ring sizes itself to the output's
# requests (the dmix, woken late, asks for 85 ms at once), and a fixed one
# would be filled whole, slowing the pitch fader for nothing.
export OPENDECK_MLOCK=0
export OPENDECK_IDLE_FPS=10
export OPENDECK_LAUNCH_STREAM=1
export OPENDECK_SAMPLE_RATE=48000         # the codec and the MAYA44 both run at 48 kHz
export OPENDECK_LINK_SEND=1
export OPENDECK_AUTOPLAY=0
export OPENDECK_FLIP_VIEW=waveforms       # both decks' waveforms on the screen
# The two green buttons (F1 / F2 on the pad's device, which SDL never
# reports): LOOP IN / LOOP OUT on the deck in front.
export OPENDECK_EVDEV_KEYS="${OPENDECK_EVDEV_KEYS:-TRIMUI Player1:59=loop_in,60=loop_out}"
for m in /mnt/SDCARD/Music /mnt/SDCARD/music "$GAMEDIR/music"; do
  [ -d "$m" ] && [ -n "$(ls "$m" 2>/dev/null)" ] && { export OPENDECK_MUSIC="$m"; break; }
done
[ -n "$OPENDECK_MUSIC" ] || export OPENDECK_MUSIC="$GAMEDIR/music"
[ -f controllers.toml ] && export OPENDECK_CONTROLLERS="$GAMEDIR/controllers.toml"
# A line the shell can't read (an unquoted path with spaces or brackets)
# would end this script here: check it first, and skip the file if it is bad.
if [ -f settings.env ] && ! sh -n settings.env 2>>diag.txt; then
  echo "-- settings.env NOT USED: a line in it is not valid sh (quote paths with spaces)" >> diag.txt
elif [ -f settings.env ]; then
  set -a; . ./settings.env; set +a
  echo "-- settings.env: $(grep -v '^#' settings.env | grep . | tr '\n' ' ')" >> diag.txt
fi

# ── Two decks on one 4-output interface ─────────────────────────────────────
# A bare ALSA hw device takes one stream, and each deck opens its own: so
# both go through one dmix of all four outputs (~/.asoundrc, written here
# for the card as it is numbered today), deck A on 1-2, deck B on 3-4.
want="${OPENDECK_OUT_DEVICE:-maya}"
card=$(grep -i "$want" /proc/asound/cards 2>/dev/null | sed -n 's/^ *\([0-9]*\) .*/\1/p' | head -1)
DECK_AUDIO=""
if [ -n "$card" ]; then
  fmt=$(grep -m1 'Formats:' /proc/asound/card$card/stream0 2>/dev/null)
  case "$fmt" in
    *S16_LE*) f=S16_LE ;; *S24_3LE*) f=S24_3LE ;; *S32_LE*) f=S32_LE ;; *) f=S16_LE ;;
  esac
  cat > .asoundrc <<EOF
# Written by launch.sh: the 4-output interface (card $card), shared by both decks.
# dmix takes only the card's own format: plug in front converts (the deck
# plays float).
pcm.opendeck4 {
    type plug
    slave.pcm "opendeck4mix"
    route_policy copy    # a 2-channel stream (deck A) stays on 1-2, never doubled onto 3-4
    hint { show on description "OpenDeck: card $card, outputs 1-4" }
}
pcm.opendeck4mix {
    type dmix
    ipc_key 4404
    ipc_perm 0666
    slave {
        pcm "hw:$card,0"
        channels 4
        rate 48000
        format $f
        period_size 512
        buffer_size 2048
    }
}
# The inputs, shared the same way (DVS: deck A reads 1/2, deck B 3/4).
pcm.opendeck4in {
    type dsnoop
    ipc_key 4405
    ipc_perm 0666
    slave {
        pcm "hw:$card,0"
        channels 4
        rate 48000
        format $f
        period_size 512
        buffer_size 2048
    }
    hint { show on description "OpenDeck: card $card, inputs 1-4" }
}
EOF
  # DVS (MENU → DVS, per deck): both decks read the interface's inputs
  # through one dsnoop, deck A on 1/2 and deck B on 3/4
  # (OPENDECK_DVS_INPUTS / OPENDECK_DVS_INPUTS_B in settings.env to change).
  export OPENDECK_DVS_DEVICE="${OPENDECK_DVS_DEVICE:-opendeck4in}"
  export OPENDECK_AUDIO_DEVICE=opendeck4
  export OPENDECK_AUDIO_CHANNELS=1-2
  DECK_AUDIO="--audio-device-b opendeck4 --audio-channels-b 3-4"
  echo "-- audio: card $card ($want), $f, deck A on 1-2, deck B on 3-4" >> diag.txt
else
  rm -f .asoundrc
  # The built-in output goes through TrimUI's dmix (2 048-frame periods).
  # Its client thread misses one of the dmix's wake-ups every ~10 s
  # whatever the stream asks for (examples/alsa_wakes, idle: 3-7 a minute),
  # and with cpal's default 4 096-frame buffer that left 0.7 ms in the card:
  # two in a row is a dropout. Three periods' buffer leaves 42 ms then
  # (0 near-empty wakes in 2 min), for ~43 ms more from PLAY to sound.
  # SYNC counts the card's latency, so it is not moved by it.
  export OPENDECK_AUDIO_PERIOD="${OPENDECK_AUDIO_PERIOD:-6144}"
  echo "-- audio: no '$want' interface: both decks on the default output, ${OPENDECK_AUDIO_PERIOD}-frame buffer" >> diag.txt
fi

# ── Where it runs from (a FAT card may not run programs: then from /tmp) ───
BIN="$GAMEDIR"
chmod +x opendeck lib/ld-linux-aarch64.so.1 2>/dev/null
LIBS="/usr/trimui/lib"                    # TrimUI's own SDL: it has the display driver
runs() { LD_LIBRARY_PATH="$LIBS:$LD_LIBRARY_PATH" "$1/opendeck" --version >/dev/null 2>&1 ||
         "$1/lib/ld-linux-aarch64.so.1" --library-path "$LIBS:$1/lib:$1/lib/sdl" "$1/opendeck" --version >/dev/null 2>&1; }
if ! runs "$BIN"; then
  BIN=/tmp/opendeck-run
  rm -rf "$BIN"; mkdir -p "$BIN" && cp -r opendeck lib "$BIN/" && chmod +x "$BIN/opendeck" "$BIN/lib/ld-linux-aarch64.so.1"
  echo "-- running from $BIN" >> diag.txt
fi
{
  echo "-- the binary"
  LD_LIBRARY_PATH="$LIBS:$LD_LIBRARY_PATH" "$BIN/opendeck" --version 2>&1 | head -3
  "$BIN/lib/ld-linux-aarch64.so.1" --library-path "$LIBS:$BIN/lib:$BIN/lib/sdl" "$BIN/opendeck" --version 2>&1 | head -3
  echo "-- audio devices"
  LD_LIBRARY_PATH="$LIBS:$LD_LIBRARY_PATH" "$BIN/opendeck" --list-audio-devices 2>&1 | head -30
} >> diag.txt 2>&1

run() {
  if LD_LIBRARY_PATH="$LIBS:$LD_LIBRARY_PATH" "$BIN/opendeck" --version >/dev/null 2>&1; then
    LD_LIBRARY_PATH="$LIBS:$LD_LIBRARY_PATH" "$BIN/opendeck" "$@"
  else
    "$BIN/lib/ld-linux-aarch64.so.1" --library-path "$LIBS:$BIN/lib:$BIN/lib/sdl" "$BIN/opendeck" "$@"
  fi
}

# ── Tracks: the first two in the music folder, or OPENDECK_TRACK_A / _B ────
list=$(find "$OPENDECK_MUSIC" -maxdepth 4 -type f \( -iname '*.mp3' -o -iname '*.flac' -o -iname '*.wav' -o -iname '*.m4a' -o -iname '*.aif*' \) 2>/dev/null | sort | head -2)
a=$(echo "$list" | sed -n 1p); b=$(echo "$list" | sed -n 2p)
# settings.env can name them: OPENDECK_TRACK_A=/mnt/SDCARD/Music/...
[ -f "$OPENDECK_TRACK_A" ] && a="$OPENDECK_TRACK_A"
[ -f "$OPENDECK_TRACK_B" ] && b="$OPENDECK_TRACK_B"
[ -n "$b" ] || b="$a"                     # one track: on both decks
echo "-- tracks: $a | $b" >> diag.txt

# ── Wi-Fi power save off while the deck runs ─────────────────────────────
# With it on, the radio dozes between the access point's beacons and every
# packet to the Brick waits up to ~300 ms (pinged: 3 ms best, 63 average,
# 314 worst): Link beats arrive late by a different amount each time and a
# synced deck wanders against the XDJ.  Put back as it was on the way out.
# OPENDECK_WIFI_POWERSAVE=keep leaves it alone.
ps_was=""
if [ "${OPENDECK_WIFI_POWERSAVE:-off}" != keep ] && command -v iw >/dev/null 2>&1; then
  ps_was=$(iw dev wlan0 get power_save 2>/dev/null | sed -n 's/.*: *//p')
  iw dev wlan0 set power_save off 2>>diag.txt
  echo "-- wifi power save: was '${ps_was:-?}', now $(iw dev wlan0 get power_save 2>/dev/null | sed -n 's/.*: *//p')" >> diag.txt
  # A reconnect (the Brick wakes, the access point changes) can turn it
  # back on: say it again every 30 s while the deck runs.
  ( while sleep "${OPENDECK_WIFI_POWERSAVE_EVERY:-30}"; do iw dev wlan0 set power_save off 2>/dev/null; done ) &
  ps_loop=$!
fi

# ── No sleep while the deck runs ──────────────────────────────────────────
# TrimUI's keymon dims after `dimtime` (system.json, 300 s) without a
# button press, then turns the LCD off and suspends (echo mem >
# /sys/power/state): a set run from a turntable or SYNC presses nothing, and
# the deck went to sleep mid-set with its audio and Wi-Fi dead on waking.
# keymon skips that while /tmp/stay_awake exists.  OPENDECK_STAY_AWAKE (a
# path, or "keep" to leave it alone) is for the test.
awake=${OPENDECK_STAY_AWAKE:-/tmp/stay_awake}; made_awake=""
if [ "$awake" != keep ] && [ ! -e "$awake" ]; then
  : > "$awake" 2>/dev/null && made_awake=1
  echo "-- sleep: held off ($awake)" >> diag.txt
fi

# ── Run: TrimUI's display driver first, then KMSDRM; GPU, then software ────
: > log.txt
ok=0
for vd in auto mali KMSDRM; do
  if [ "$vd" = auto ]; then unset SDL_VIDEODRIVER; else export SDL_VIDEODRIVER=$vd; fi
  for rd in opengles2 software; do
    echo "== video $vd, renderer $rd ==" >> log.txt
    start=$(date +%s)
    if [ -z "$a" ]; then
      SDL_RENDER_DRIVER=$rd run >> log.txt 2>&1
    elif [ "${OPENDECK_DECKS:-2}" = 1 ]; then
      SDL_RENDER_DRIVER=$rd run "$a" >> log.txt 2>&1
    else
      # shellcheck disable=SC2086
      SDL_RENDER_DRIVER=$rd run "$a" --deck-b "$b" $DECK_AUDIO >> log.txt 2>&1
    fi
    [ $(( $(date +%s) - start )) -gt 10 ] && { ok=1; break 2; }
  done
done
[ $ok = 1 ] || echo "== no video driver worked: see diag.txt ==" >> log.txt
[ -n "${ps_loop:-}" ] && kill "$ps_loop" 2>/dev/null
[ -n "$made_awake" ] && rm -f "$awake"
[ "$ps_was" = on ] && iw dev wlan0 set power_save on 2>/dev/null
sync
