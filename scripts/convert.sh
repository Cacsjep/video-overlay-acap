#!/bin/bash
# Converts any video into what the player plays best: MPEG-2 in a transport stream, at most
# 1920 x 1080, 25 pictures a second, no sound. Uses the ffmpeg of the build container, so the PC
# needs none:   bash scripts/convert.sh <video> [result.ts] [width of the result, default 1920] [kbit/s, default 6000]
set -euo pipefail
export MSYS_NO_PATHCONV=1
IN=${1:?Usage: bash scripts/convert.sh <video> [result.ts] [width] [kbit/s]}
OUT=${2:-${IN%.*}.ts}
WIDTH=${3:-1920}
KBIT=${4:-6000}
C=overlaybench-builder
[ -n "$(docker ps -q -f name=^$C\$)" ] || { echo "error: the build container is not running, run scripts/docker-build.sh once" >&2; exit 1; }
docker exec $C bash -c 'rm -rf /convert && mkdir -p /convert'
docker cp "$IN" $C:/convert/in >/dev/null
# Never enlarged, the shape kept, even sizes. No B-frames: measured on the camera they cost about a
# quarter more CPU to decode, for the same size and quality.
docker exec $C ffmpeg -hide_banner -loglevel error -stats -y -i /convert/in -an \
  -vf "scale=w='min($WIDTH,iw)':h='min(1080,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2,fps=25,format=yuv420p" \
  -c:v mpeg2video -b:v "${KBIT}k" -maxrate "$((KBIT * 3 / 2))k" -bufsize 4M -g 12 -bf 0 -f mpegts /convert/out.ts
docker cp $C:/convert/out.ts "$OUT" >/dev/null
docker exec $C rm -rf /convert
ls -l "$OUT"
