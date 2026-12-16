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

setup() {
  rm -rf "$work/app" "$work/bin"; mkdir -p "$work/app" "$work/bin"
  cp "$here/deploy/trimui/launch.sh" "$work/app/"
  # The deck: answers --version, and records the power save it ran under.
  cat > "$work/app/opendeck" <<EOF
#!/bin/sh
case "\$1" in --version|--list-audio-devices) echo opendeck; exit 0;; esac
cat "$work/ps" >> "$work/ran-with"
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
PATH="$work/bin:$PATH" sh "$work/app/launch.sh" >/dev/null 2>&1 || true
[ -s "$work/ran-with" ] || fail "the deck never ran"
grep -qx on "$work/ran-with" && fail "the deck ran with power save on: $(tr '\n' ' ' < "$work/ran-with")"
[ "$(cat "$work/ps")" = on ] || fail "power save not put back (now $(cat "$work/ps"))"
grep -q "wifi power save: was 'on', now off" "$work/app/diag.txt" || fail "diag.txt does not say what it did"
echo "ok: power save off while the deck ran, back on after"

setup
echo 'OPENDECK_WIFI_POWERSAVE=keep' > "$work/app/settings.env"
PATH="$work/bin:$PATH" sh "$work/app/launch.sh" >/dev/null 2>&1 || true
[ -s "$work/ran-with" ] || fail "the deck never ran (keep)"
[ -s "$work/sets" ] && fail "keep: power save was changed: $(tr '\n' ' ' < "$work/sets")"
echo "ok: OPENDECK_WIFI_POWERSAVE=keep leaves it alone"
