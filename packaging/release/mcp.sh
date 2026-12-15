#!/bin/bash
set -euo pipefail
[[ ${GITHUB_REPOSITORY:?} == Komdosh/komnet && ${TAG:?} =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
[[ $(git rev-parse HEAD) == "${SHA:?}" && $(git rev-parse "refs/tags/$TAG^{commit}") == "$SHA" ]] || exit 1
[[ $# == 0 || ( $# == 1 && $1 == --preflight ) ]] || exit 1
out=${RUNNER_TEMP:?}/publication
version=${TAG#v}
name=io.github.Komdosh/komnet
jq -e --arg name "$name" --arg version "$version" '.name==$name and .version==$version and
  .packages[0].identifier=="komnet" and .packages[0].version==$version' server.json >/dev/null
probe() (
  export HOME="$out/home" KOMNET_HOME="$out/home/.komnet"
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_ALLOW_PROTOCOL=file
  export GIT_AUTHOR_NAME="Release smoke" GIT_AUTHOR_EMAIL=smoke@example.invalid
  export GIT_COMMITTER_NAME="$GIT_AUTHOR_NAME" GIT_COMMITTER_EMAIL="$GIT_AUTHOR_EMAIL"
  unset GH_TOKEN
  mkdir -p "$HOME"
  cd "$HOME"
  if [[ ! -d network.git ]]; then
    git init --bare --initial-branch=main network.git
    "$out/global/bin/komnet" init --agent smoke --network fixture --repo "$PWD/network.git"
    "$out/global/bin/komnet" room create sample
    "$out/global/bin/komnet" doctor
  fi
  # Resolve the advertised command from npm, independently of preinstalled global tools.
  export npm_config_yes=true npm_config_prefix="$HOME/npm-prefix"
  npx komnet mcp <<'FRAMES' | jq -es --arg version "$version" '
    length==2 and .[0].result.serverInfo.version==$version and (.[1].result.tools|length)==18'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"check","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
FRAMES
)
visible() {
  local status
  status=$(curl --silent --show-error --retry 3 -o "$out/registry" -w '%{http_code}' \
    "https://registry.modelcontextprotocol.io/v0.1/servers/io.github.Komdosh%2Fkomnet/versions/$version") || exit 1
  [[ $status != 404 ]] || return 1
  [[ $status == 200 ]] || { echo "MCP registry returned HTTP $status" >&2; exit 1; }
  jq -e --arg name "$name" --arg version "$version" '(.server // .) |
    .name==$name and .version==$version and (.packages|any(.identifier=="komnet" and
    .version==$version and .registryType=="npm" and .runtimeHint=="npx" and
    .transport.type=="stdio" and .packageArguments[0].value=="mcp"))' "$out/registry" >/dev/null ||
    { echo "MCP registry conflict" >&2; exit 1; }
}
if [[ ${1:-} == --preflight ]]; then
  visible || exit 0
  exit 0
fi
probe
if ! visible; then
  # GitHub release v1.8.1. Verify the pinned publisher before giving it OIDC.
  publisher_digest=a06c9096dcb9727c13555b6be26c7effa707b01f06a4c561ba7a3635443cf2cc
  publisher="$RUNNER_TEMP/mcp-publisher"
  curl -fsSL --retry 3 https://github.com/modelcontextprotocol/registry/releases/download/v1.8.1/mcp-publisher_linux_amd64.tar.gz >"$publisher.tar.gz"
  test "$(shasum -a 256 "$publisher.tar.gz" | cut -d' ' -f1)" = "$publisher_digest"
  tar -xzf "$publisher.tar.gz" -C "$RUNNER_TEMP" mcp-publisher
  "$publisher" login github-oidc
  "$publisher" publish
  for _ in {1..12}; do
    if visible; then break; fi
    sleep 5
  done
  visible
fi
probe
record=$(jq -c '. + {github:true,npm:true,mcp:true}' "$out/record.json")
marker="<!-- komnet-complete $record -->"
receipt() {
  gh release view "$TAG" --json body |
    jq -r '.body|split("\n")[]|select(startswith("<!-- komnet-complete "))'
}
prior=$(receipt)
if [[ -z $prior ]]; then
  printf '\n%s\n' "$marker" >>"$out/notes"
  gh release edit "$TAG" --notes-file "$out/notes"
  prior=$(receipt)
fi
test "$prior" = "$marker"
echo "$record" >"$out/results.json"
