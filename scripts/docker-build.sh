#!/bin/bash
# Copies the sources into a build container, runs scripts/build.sh there and copies build/ back.
# No folder is shared with Docker.
set -euo pipefail
cd "$(dirname "$0")/.."
export MSYS_NO_PATHCONV=1
C=overlaybench-builder
if [ -z "$(docker ps -q -f name=^$C\$)" ]; then
  docker rm -f $C >/dev/null 2>&1 || true
  docker run -d --name $C -v overlaybench-target:/target -v overlaybench-registry:/opt/rust/cargo/registry overlaybench-build sleep infinity >/dev/null
fi
docker exec $C bash -c 'rm -rf /src && mkdir -p /src'
tar -c --exclude=./ui/node_modules --exclude=./player-ui/node_modules --exclude=./clips --exclude=./target --exclude=./build --exclude=./results --exclude=./.git --exclude=./camera.env . | docker exec -i $C tar -x -C /src
docker exec $C bash scripts/build.sh "$@"
mkdir -p build
docker cp $C:/src/build/. build/
