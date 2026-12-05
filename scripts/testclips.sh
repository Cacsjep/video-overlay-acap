#!/bin/bash
# Makes the small test files scripts/e2e.mjs needs, in clips/t, with the ffmpeg of the build
# container: a 3 s clip, files the camera has to convert (4K, 60 pictures a second, 4:2:2, H.264) and one that is no video.
set -euo pipefail
cd "$(dirname "$0")/.."
export MSYS_NO_PATHCONV=1
C=overlaybench-builder
[ -n "$(docker ps -q -f name=^$C\$)" ] || { echo "error: the build container is not running, run scripts/docker-build.sh once" >&2; exit 1; }
docker exec $C bash -c '
  set -e
  rm -rf /testclips && mkdir -p /testclips && cd /testclips
  make() { ffmpeg -hide_banner -loglevel error -y -f lavfi -i "testsrc2=size=$1:rate=$2" -t $3 -pix_fmt $4 -c:v mpeg2video -b:v $5 -g 12 -bf 0 $6; }
  make 960x540 25 3 yuv420p 2M short.ts
  make 3840x2160 25 1 yuv420p 8M big4k.ts
  make 640x360 60 1 yuv420p 2M fast60.ts
  make 640x360 25 1 yuv422p 2M chroma422.ts
  ffmpeg -hide_banner -loglevel error -y -f lavfi -i "testsrc2=size=640x360:rate=30" -t 2 -pix_fmt yuv420p -c:v libx264 -profile:v high -b:v 1M h264.mp4
  head -c 150000 /dev/urandom > garbage.ts'
mkdir -p clips/t
docker cp $C:/testclips/. clips/t/
docker exec $C rm -rf /testclips
ls -l clips/t
