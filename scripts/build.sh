#!/bin/bash
# Runs inside the build image (see Dockerfile) with the project at /src; scripts/docker-build.sh
# calls it. Ends with build/*.eap, one per app: the player (Video Overlay) and the benchmark app
# (Overlay Bench). Needs ui/dist and player-ui/dist (npm run build in each).
set -euo pipefail
cd /src
export CARGO_TARGET_DIR=/target
for page in ui player-ui; do
  [ -f $page/dist/index.html ] || { echo "error: $page/dist is missing, run 'npm run build' in $page/ first" >&2; exit 1; }
done

echo "== binaries (aarch64)"
# C code (src/dec.c) is compiled with the SDK's cross compiler. Only the target-specific variables
# are set, so build scripts that run on this machine keep the native compiler.
SDK_CC=$(unset LD_LIBRARY_PATH; . /opt/axis/acapsdk/environment-setup* >/dev/null && echo "$CC")
SDK_AR=$(unset LD_LIBRARY_PATH; . /opt/axis/acapsdk/environment-setup* >/dev/null && echo "$AR")
export CC_aarch64_unknown_linux_gnu="$SDK_CC" AR_aarch64_unknown_linux_gnu="$SDK_AR" FFMPEG_DIR=/opt/ffmpeg
cargo build --release --target aarch64-unknown-linux-gnu --features embed
mkdir -p /src/build
rm -f /src/build/*.eap

# package <binary> <folder with manifest.json>
package() {
  local BIN=/target/aarch64-unknown-linux-gnu/release/$1
  echo "== $1: libraries the binary needs to load (camera libraries are opened at run time, none may be here)"
  local NEEDED
  NEEDED=$(readelf -d "$BIN" | grep NEEDED || true)
  echo "$NEEDED"
  if echo "$NEEDED" | grep -qvE 'lib(c|m|dl|pthread|rt|gcc_s)\.so|ld-linux'; then
    echo "error: the binary is linked against a library that not every device has" >&2
    exit 1
  fi
  local STAGE=/tmp/stage-$1
  rm -rf "$STAGE" && mkdir -p "$STAGE"
  cp -r "$2"/. "$STAGE/"
  cp "$BIN" "$STAGE/$1"
  (
    cd "$STAGE"
    . /opt/axis/acapsdk/environment-setup* >/dev/null
    acap-build --build no-build . >/dev/null
  )
  cp "$STAGE"/*.eap /src/build/
}
package videooverlay player-app
package overlaybench app
ls -l /src/build/*.eap
