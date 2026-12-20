#!/usr/bin/env bash
# One DJ2Go, two decks, through opendeck-hub — end to end on one machine,
# with the controller emulated (dj2go-emu), the real hub, and two real
# OpenDeck decks.  Pass/fail comes from the LEDs the decks send back through
# the hub to the emulated controller, so the whole loop is checked:
#
#   dj2go-emu ──MIDI──▶ opendeck-hub ──UDP──▶ deck A (--deck A)
#        ▲                   │        └─UDP──▶ deck B (--deck B)
#        └──────LEDs─────────┘◀──────UDP── each deck's PLAY / CUE lamps
#
# Safe beside real players: Link stays on loopback (OPENDECK_LINK_IFACE=lo)
# and receive-only; audio goes to a PipeWire null sink, never the speakers.
# Needs: xvfb-run, ffmpeg, pactl (PipeWire), an ALSA sequencer.
#
#   tools/dj2go-hub-test.sh            # builds, runs, prints PASS / FAIL
#   KEEP=1 tools/dj2go-hub-test.sh     # keep the logs directory
set -u
cd "$(dirname "$0")/.."
cargo build -q -p opendeck-midihub -p opendeck-app --bin opendeck --bin opendeck-hub --bin dj2go-emu || exit 1
BIN=target/debug
W=$(mktemp -d)
PAD="HubTestPad$$"            # no "DJ2Go" in it, so the decks' own USB preset ignores it
PA=$((17100 + $$ % 400)); PB=$((PA + 1))
pids=()
cleanup() {
    # Each piece runs in its own process group (setsid): killing the group
    # takes xvfb-run's children too (killing xvfb-run alone left the decks running).
    for p in "${pids[@]}"; do kill -- -"$p" 2>/dev/null || kill "$p" 2>/dev/null; done
    wait 2>/dev/null
    [ -n "${SINK:-}" ] && pactl unload-module "$SINK" 2>/dev/null
    [ -z "${KEEP:-}" ] && rm -rf "$W" || echo "logs: $W"
}
trap cleanup EXIT

SINK=$(pactl load-module module-null-sink sink_name=opendeck_hubtest rate=48000) || { echo "no PipeWire/pactl"; exit 1; }
ffmpeg -loglevel error -f lavfi -i "sine=frequency=440:duration=60" -ar 48000 -ac 2 "$W/tone.wav" || exit 1

for d in A B; do
    port=$PA; [ $d = B ] && port=$PB
    cat > "$W/$d.toml" <<EOF
[[surface]]
name = "dj2go-net"
like = "dj2go"
[surface.midi]
udp = "127.0.0.1:$port"
EOF
    env -u WAYLAND_DISPLAY WINIT_UNIX_BACKEND=x11 WINIT_X11_SCALE_FACTOR=1 \
        OPENDECK_LINK_IFACE=lo PIPEWIRE_NODE=opendeck_hubtest RUST_LOG=opendeck_app::surface=info \
        HOME="$W/home$d" XDG_DATA_HOME="$W/home$d/.local/share" \
        setsid xvfb-run -a -s "-screen 0 1280x800x24" \
        "$BIN/opendeck" --deck $d --player $([ $d = A ] && echo 3 || echo 4) --link-receive-only \
            --controllers "$W/$d.toml" "$W/tone.wav" > "$W/deck$d.log" 2>&1 &
    pids+=($!)
done

# The pad first (the hub finds it by name), then the hub.
mkfifo "$W/pad.in"
setsid "$BIN/dj2go-emu" --name "$PAD" < "$W/pad.in" > "$W/pad.log" 2>&1 &
pids+=($!)
exec 3> "$W/pad.in"
echo "# boot" >&3
sleep 1
setsid "$BIN/opendeck-hub" --midi "$PAD" --to 127.0.0.1:$PA --to 127.0.0.1:$PB > "$W/hub.log" 2>&1 &
pids+=($!)

# Wait for both decks to listen and the hub to hold the pad.
for _ in $(seq 60); do
    grep -q "listening for opendeck-hub" "$W/deckA.log" && grep -q "listening for opendeck-hub" "$W/deckB.log" \
        && grep -q "connected to" "$W/hub.log" && break
    sleep 0.5
done
sleep 4   # tracks loaded, first lamps sent

say() { echo "$1" >&3; sleep "${2:-2}"; }
mark() { echo "# $1" >&3; }
mark playA;        say "play A" 3
mark playB;        say "play B" 3
mark stopA;        say "play A" 3   # (deck A starts again)
echo quit >&3; sleep 0.5

# A LED's state when step $2 begins (its last message before that marker).
# (from the start of the log: a lamp sent before the first marker still counts)
last() { awk -v to="== $2" -v led="$3" '
    $0==to {exit} $1=="led" && $2==led {s=$3} END {print s}' "$W/pad.log"; }
# Did a LED change at all between two marks? (blinking = it did)
changes() { awk -v from="== $1" -v to="== $2" -v led="$3" '
    $0==from {on=1; next} $0==to {on=0} on && $1=="led" && $2==led {n++} END {print n+0}' "$W/pad.log"; }

fail=0
check() { if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1 (got '$2', want '$3')"; fail=1; fi; }
# Blinking: 4+ changes in a step (2 Hz for 3 s is ~12; a press can add one or two).
blinks() { [ "$(changes "$@")" -ge 4 ] && echo blink || echo steady; }
# A track named on the command line starts playing at launch: both decks play.
check "at launch deck A plays (PLAY lamp on)"     "$(last boot playA PLAY-A)" on
check "at launch deck B plays (PLAY lamp on)"     "$(last boot playA PLAY-B)" on
check "PLAY A: deck A pauses (PLAY blinks)"       "$(blinks playA playB PLAY-A)" blink
check "PLAY A: deck A's CUE lamp on"              "$(last playA playB CUE-A)" on
check "PLAY A: deck B keeps playing"              "$(blinks playA playB PLAY-B)" steady
check "PLAY B: deck B pauses (PLAY blinks)"       "$(blinks playB stopA PLAY-B)" blink
check "PLAY B: deck A still paused"               "$(blinks playB stopA PLAY-A)" blink
# (if the blink was in its "on" half at the press, no message is needed:
#  so the lamp's last state over the whole run, then steady after the press)
check "PLAY A again: deck A plays (lamp on)"      "$(last boot zzz PLAY-A)" on
check "PLAY A again: deck A's lamp steady"        "$(blinks stopA zzz PLAY-A)" steady
check "PLAY A again: deck B still paused"         "$(blinks stopA zzz PLAY-B)" blink
if grep -q "midi rx \[dj2go\]" "$W/deckA.log" "$W/deckB.log"; then echo "FAIL  a deck heard the pad directly"; fail=1; fi
[ $fail = 0 ] && echo PASS || { echo FAIL; KEEP=1; }
exit $fail
