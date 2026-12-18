#!/usr/bin/env bash
# Package OpenDeck for TrimUI handhelds (Brick, Brick Pro, Smart Pro; stock
# firmware), laid out like the SD card, so it copies on in one go:
#
#   Apps/OpenDeck/              the deck, its fallback libraries, launch.sh;
#                               config.json puts it in the stock Apps menu
#   Roms/ports/OpenDeck.sh      a Ports entry too (PortMaster-style setups),
#                               running the same Apps/OpenDeck/launch.sh
#
#   deploy/pi/cross/build.sh r36 && deploy/trimui/package.sh [--dial <this computer's IP>]
#   → target/trimui/opendeck-trimui.zip and target/trimui/sdcard/
#
# --dial puts the development shell in (dial + dial-hosts.txt): the handheld
# calls that computer on port 4448 (deploy/trimui/README.md).  Leave it out
# for a build to hand to anyone else.
set -euo pipefail
cd "$(dirname "$0")/../.."
dial_host=""
[ "${1:-}" = --dial ] && dial_host="${2:?--dial needs the address of this computer}"
bin=target/r36/aarch64-unknown-linux-gnu/release/opendeck-stripped
[ -f "$bin" ] || { echo "no $bin — run deploy/pi/cross/build.sh r36 first" >&2; exit 1; }
mkdir -p target/trimui
rm -rf target/trimui/sdcard
od=target/trimui/sdcard/Apps/OpenDeck
mkdir -p "$od/music" "$od/lib/sdl" target/trimui/sdcard/Roms/ports
install -m 755 deploy/trimui/OpenDeck.sh target/trimui/sdcard/Roms/ports/OpenDeck.sh
install -m 755 deploy/trimui/launch.sh "$od/launch.sh"
cp deploy/trimui/config.json deploy/trimui/README.md "$od/"
cp deploy/trimui/icon.png "$od/icon.png"
install -m 755 "$bin" "$od/opendeck"
cp COPYING "$od/COPYING" 2>/dev/null || true
# The build's own glibc, libstdc++, ALSA and SDL: for an OS whose glibc is too
# old.  TrimUI's own SDL (/usr/trimui/lib) is still preferred: it has the display.
docker run --rm -u "$(id -u):$(id -g)" -v "$PWD/$od/lib":/out opendeck-cross-r36 sh -c '
  for l in ld-linux-aarch64.so.1 libc.so.6 libm.so.6 libpthread.so.0 libdl.so.2 librt.so.1 libgcc_s.so.1 libstdc++.so.6; do
    cp -L /usr/aarch64-linux-gnu/lib/$l /out/; done
  cp -L /usr/lib/aarch64-linux-gnu/libasound.so.2 /out/
  cp -L /opt/sdl-aarch64/lib/libSDL2-2.0.so.0 /out/sdl/'
chmod 755 "$od/lib/ld-linux-aarch64.so.1"
if [ -n "$dial_host" ]; then
  docker run --rm -u "$(id -u):$(id -g)" -v "$PWD/deploy/trimui":/src -v "$PWD/$od":/out opendeck-cross-r36 \
    sh -c 'aarch64-linux-gnu-gcc -O2 -Wall -static -s -o /out/dial /src/dial.c'
  echo "$dial_host" > "$od/dial-hosts.txt"
  echo 4448 > "$od/dial-port"
fi
rm -f target/trimui/opendeck-trimui.zip
(cd target/trimui/sdcard && zip -qr ../opendeck-trimui.zip Apps Roms)
echo "target/trimui/opendeck-trimui.zip ($(du -h target/trimui/opendeck-trimui.zip | cut -f1))${dial_host:+, dials $dial_host:4448}"
