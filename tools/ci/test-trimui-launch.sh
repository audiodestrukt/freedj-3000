#!/bin/sh
# The TrimUI launcher, run as a launch from the menu would run it, with a
# stand-in deck and a stand-in `iw`: it must turn Wi-Fi power save off
# while the deck runs (Link beats to a dozing radio arrive up to ~300 ms
# late and a synced deck wanders against the XDJ), put it back on the way
# out, and leave it alone when settings.env says keep.
set -eu
here=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export OPENDECK_STAY_AWAKE="$work/stay_awake"   # never the real /tmp/stay_awake
export OPENDECK_OUT_DEVICE=no-such-interface      # the built-in output, whatever cards this machine has

setup() {
  rm -rf "$work/app" "$work/bin"; mkdir -p "$work/app" "$work/bin"
  cp "$here/deploy/trimui/launch.sh" "$work/app/"
  # The deck: answers --version, and records the power save it ran under.
  cat > "$work/app/opendeck" <<EOF
#!/bin/sh
case "\$1" in --version|--list-audio-devices) echo opendeck; exit 0;; esac
cat "$work/ps" >> "$work/ran-with"
echo "\$OPENDECK_STRETCH" > "$work/stretch"
echo "\$OPENDECK_RING_MS" > "$work/ring"
echo "\$OPENDECK_AUDIO_PERIOD" > "$work/period"
[ -e "$work/stay_awake" ] && echo yes > "$work/awake-while" || echo no > "$work/awake-while"
EOF
  # iw: power save is a file.
  cat > "$work/bin/iw" <<EOF
#!/bin/sh
case "\$*" in
  "dev wlan0 get power_save") echo "Power save: \$(cat "$work/ps")";;
  "dev wlan0 set power_save "*) echo "\$5" > "$work/ps"; echo "\$5" >> "$work/sets";;
esac
EOF
  chmod +x "$work/app/opendeck" "$work/bin/iw"
  echo on > "$work/ps"; : > "$work/sets"; : > "$work/ran-with"
}
fail() { echo "FAIL: $*"; exit 1; }

setup
OPENDECK_STAY_AWAKE="$work/stay_awake" PATH="$work/bin:$PATH" sh "$work/app/launch.sh" >/dev/null 2>&1 || true
[ -s "$work/ran-with" ] || fail "the deck never ran"
[ "$(cat "$work/awake-while")" = yes ] || fail "TrimUI could put the deck to sleep: no stay_awake while it ran"
[ -e "$work/stay_awake" ] && fail "stay_awake left behind after the deck quit"
echo "ok: no sleep while the deck ran, sleep allowed again after"
grep -qx on "$work/ran-with" && fail "the deck ran with power save on: $(tr '\n' ' ' < "$work/ran-with")"
[ "$(cat "$work/ps")" = on ] || fail "power save not put back (now $(cat "$work/ps"))"
grep -q "wifi power save: was 'on', now off" "$work/app/diag.txt" || fail "diag.txt does not say what it did"
echo "ok: power save off while the deck ran, back on after"
[ "$(cat "$work/stretch")" = r3-short ] || fail "key lock: $(cat "$work/stretch"), want r3-short"
echo "ok: key lock on Rubber Band R3 short"
[ -z "$(cat "$work/ring")" ] || fail "OPENDECK_RING_MS=$(cat "$work/ring"): a fixed ring is filled whole; the deck sizes its own"
echo "ok: the deck sizes its own ring"
[ "$(cat "$work/period")" = 6144 ] || fail "built-in output: OPENDECK_AUDIO_PERIOD=$(cat "$work/period"), want 6144 (three dmix periods)"
echo "ok: the built-in output gets three dmix periods of buffer"

# A reconnect turns it back on mid-set: the launcher says off again, and
# stops saying it once the deck has quit.
setup
cat > "$work/app/opendeck" <<EOF
#!/bin/sh
case "\$1" in --version|--list-audio-devices) echo opendeck; exit 0;; esac
echo on > "$work/ps"; sleep 3; cat "$work/ps" >> "$work/ran-with"
EOF
chmod +x "$work/app/opendeck"
OPENDECK_WIFI_POWERSAVE_EVERY=1 PATH="$work/bin:$PATH" sh "$work/app/launch.sh" >/dev/null 2>&1 || true
[ "$(head -1 "$work/ran-with")" = off ] || fail "power save left on after a reconnect: $(tr '\n' ' ' < "$work/ran-with")"
sleep 2
[ "$(cat "$work/ps")" = on ] || fail "still turning it off after the deck quit"
echo "ok: off again after a reconnect, and left alone after the deck quit"

setup
printf 'OPENDECK_WIFI_POWERSAVE=keep\nOPENDECK_STRETCH=bungee\n' > "$work/app/settings.env"
PATH="$work/bin:$PATH" sh "$work/app/launch.sh" >/dev/null 2>&1 || true
[ -s "$work/ran-with" ] || fail "the deck never ran (keep)"
[ -s "$work/sets" ] && fail "keep: power save was changed: $(tr '\n' ' ' < "$work/sets")"
echo "ok: OPENDECK_WIFI_POWERSAVE=keep leaves it alone"
[ "$(cat "$work/stretch")" = bungee ] || fail "settings.env's stretcher not used: $(cat "$work/stretch")"
echo "ok: settings.env picks the stretcher"
