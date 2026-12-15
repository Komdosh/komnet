#!/bin/bash
# Test the locally built Linux binary through both supported build contexts.
set -euo pipefail
binary=${1:?pass a Linux komnet executable}
version=${2:?pass a version}
scratch=$(mktemp -d)
image="komnet-introspection-check:$$"
volume="komnet-introspection-check-$$"
cleanup() {
  docker image rm "$image" >/dev/null 2>&1 || true
  docker volume rm "$volume" >/dev/null 2>&1 || true
  rm -rf "$scratch"
}
trap cleanup EXIT
mkdir -p "$scratch/usr/local/bin"
cp "$binary" "$scratch/usr/local/bin/komnet"

verify() {
  local room=$1
  shift
  docker run --rm --network none -i "$@" "$image" <<'FRAMES' >"$scratch/results"
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"check","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"komnet_rooms","arguments":{}}}
FRAMES
  jq -es --arg version "$version" --arg room "$room" '
    length == 3 and .[0].result.serverInfo.version == $version and
    (.[1].result.tools | length == 18) and
    (.[2].result.content[0].text | contains($room))' "$scratch/results"
}
for context in . docker/introspection; do
  docker buildx build --load --build-context "verified=$scratch" \
    --build-arg KOMNET_SOURCE=verified -t "$image" -f docker/introspection/Dockerfile "$context"
  verify general
  docker volume create "$volume" >/dev/null
  mount="$volume:/home/komnet/.komnet"
  docker run --rm --network none -v "$mount" --entrypoint sh "$image" -ec '
    remote="$KOMNET_HOME/local.git"
    git init --bare --quiet --initial-branch=main "$remote"
    komnet init --repo "$remote" --network fixture --agent operator
    komnet room create saved
  '
  verify saved -v "$mount"
  docker volume rm "$volume" >/dev/null
done
