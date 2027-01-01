#!/usr/bin/env bash
# Launch check for the iOS app: build it for the simulator, start it on an
# iPad and an iPhone, and fail unless it is still running after WAIT seconds
# with no panic in its log and no crash report. Each device is launched twice:
# the second launch reads the state the first one saved.
#
#   tools/ci/ios-sim-smoke.sh [repo]      (macOS with Xcode; repo defaults to .)
#
# OUT (default ios-sim-smoke/) gets a screenshot and the deck's log per launch.
# STATE=<dir> is copied into the app's Documents before the first launch, to
# start from the files an older version left.
set -uo pipefail
REPO=$(cd "${1:-.}" && pwd)
OUT=${OUT:-$PWD/ios-sim-smoke}
WAIT=${WAIT:-20}
mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
fail=0

# A track to bundle (the app seeds Documents from it and loads it at launch):
# 20 s of clicks at 120 BPM, so the load, analysis and audio paths all run.
TRACK="$OUT/smoke-click.wav"
python3 - "$TRACK" <<'PY'
import math, struct, sys, wave
sr = 44100
w = wave.open(sys.argv[1], "wb"); w.setnchannels(2); w.setsampwidth(2); w.setframerate(sr)
buf = bytearray()
for n in range(sr * 20):
    t = (n % (sr // 2)) / sr
    v = int(20000 * math.exp(-t * 60) * math.sin(2 * math.pi * 90 * t))
    buf += struct.pack("<hh", v, v)
w.writeframes(bytes(buf)); w.close()
PY

echo "::group::build for the simulator"
( cd "$REPO/ios" && xcodebuild -project freedj.xcodeproj -scheme freedj \
    -configuration Release -sdk iphonesimulator -arch arm64 \
    -derivedDataPath "$OUT/derived" CODE_SIGNING_ALLOWED=NO \
    FREEDJ_TRACK="$TRACK" build ) > "$OUT/xcodebuild.log" 2>&1
rc=$?
tail -n 40 "$OUT/xcodebuild.log"
echo "::endgroup::"
[ $rc -eq 0 ] || { echo "FAIL: the simulator build failed (xcodebuild.log)"; exit 1; }
APP="$OUT/derived/Build/Products/Release-iphonesimulator/freedj.app"
BID=$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$APP/Info.plist")

# The newest available simulator whose name starts with $1 (iPad / iPhone).
pick() {
    xcrun simctl list devices available -j | python3 -c '
import json, sys
best = None
for rt, devs in json.load(sys.stdin)["devices"].items():
    if "iOS" not in rt: continue
    for d in devs:
        if d["name"].startswith(sys.argv[1]) and (best is None or rt > best[0]): best = (rt, d["udid"], d["name"])
if best: print(best[1], best[2])' "$1"
}

reports() { ls "$HOME/Library/Logs/DiagnosticReports" 2>/dev/null | grep -i '^freedj' | sort; }

# launch <udid> <label>: start the app, watch it for WAIT seconds.
launch() {
    local udid=$1 label=$2 before pid docs alive=1 bad=0
    before=$(reports)
    pid=$(xcrun simctl launch --terminate-running-process "$udid" "$BID" | awk -F': ' '{print $2}')
    [ -n "$pid" ] || { echo "FAIL $label: simctl launch gave no pid"; return 1; }
    for _ in $(seq "$WAIT"); do sleep 1; kill -0 "$pid" 2>/dev/null || { alive=0; break; }; done
    xcrun simctl io "$udid" screenshot "$OUT/$label.png" >/dev/null 2>&1
    docs=$(xcrun simctl get_app_container "$udid" "$BID" data)/Documents
    cp "$docs/opendeck-log.txt" "$OUT/$label.log" 2>/dev/null
    [ $alive -eq 1 ] || { echo "FAIL $label: the app died within ${WAIT}s of launch"; bad=1; }
    grep -n 'panic: ' "$OUT/$label.log" 2>/dev/null && { echo "FAIL $label: panic in opendeck-log.txt"; bad=1; }
    local new; new=$(comm -13 <(echo "$before") <(reports))
    [ -z "$new" ] || { echo "FAIL $label: crash report $new"; bad=1; }
    if [ $bad -eq 1 ]; then
        echo "::group::$label: opendeck-log.txt";  cat "$OUT/$label.log" 2>/dev/null | tail -n 80; echo "::endgroup::"
        for r in $new; do
            cp "$HOME/Library/Logs/DiagnosticReports/$r" "$OUT/$label-$r"
            echo "::group::$label: $r"; head -c 12000 "$OUT/$label-$r"; echo; echo "::endgroup::"
        done
        echo "::group::$label: system log"
        xcrun simctl spawn "$udid" log show --last 1m --style compact --predicate 'process == "freedj"' 2>/dev/null | tail -n 60
        echo "::endgroup::"
    else
        grep -q 'audio playback started' "$OUT/$label.log" || echo "note $label: no 'audio playback started' in the log"
        echo "ok   $label: running after ${WAIT}s"
    fi
    xcrun simctl terminate "$udid" "$BID" >/dev/null 2>&1
    return $bad
}

for kind in iPad iPhone; do
    read -r udid name < <(pick "$kind")
    [ -n "${udid:-}" ] || { echo "FAIL: no $kind simulator available"; fail=1; continue; }
    echo "== $kind: $name"
    xcrun simctl bootstatus "$udid" -b >/dev/null
    xcrun simctl uninstall "$udid" "$BID" >/dev/null 2>&1
    xcrun simctl install "$udid" "$APP" || { echo "FAIL $kind: install"; fail=1; continue; }
    if [ -n "${STATE:-}" ]; then
        docs=$(xcrun simctl get_app_container "$udid" "$BID" data)/Documents
        mkdir -p "$docs" && cp -R "$STATE"/. "$docs"/
    fi
    launch "$udid" "$kind-first"  || fail=1
    launch "$udid" "$kind-second" || fail=1
    xcrun simctl shutdown "$udid" >/dev/null 2>&1
done

[ $fail -eq 0 ] && echo "PASS: the iOS app launches" || echo "FAIL: see above"
exit $fail
