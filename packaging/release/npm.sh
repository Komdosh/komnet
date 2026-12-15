#!/bin/bash
set -euo pipefail
[[ ${GITHUB_REPOSITORY:?} == Komdosh/komnet && ${TAG:?} =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
[[ $(git rev-parse HEAD) == "${SHA:?}" && $(git rev-parse "refs/tags/$TAG^{commit}") == "$SHA" ]] || exit 1
[[ $# == 0 || ( $# == 1 && $1 == --preflight ) ]] || exit 1
version=${TAG#v}
out=${RUNNER_TEMP:?}/publication
prefix=$out/pinned
mkdir -p "$prefix"
packages=( @komnet/komnet-{win32-{x64,arm64},darwin-{x64,arm64},linux-{x64,arm64}-{gnu,musl}} @komnet/{protocol,core,daemon,mcp} komnet )
files=()
for package in "${packages[@]}"; do
  name=${package#@}
  file="dist-bin/npm/${name//\//-}-$version.tgz"
  files+=("$file")
  tar -xOzf "$file" package/package.json |
    jq -e --arg version "$version" --arg name "$package" '.version==$version and .name==$name' >/dev/null
done
(
  cd dist-bin/npm
  test "$(find . -name '*.tgz' | wc -l)" -eq 13
  # Recompute the exact expected set. Repeated entries must never substitute
  # for a missing package, even when the repeated digest is valid.
  LC_ALL=C shasum -a 512 ./*.tgz | LC_ALL=C sort >"$out/expected"
  LC_ALL=C sort SHA512SUMS | diff -u "$out/expected" -
)

# HTTP 404 alone means unpublished. Never infer absence from an auth or network failure.
present() {
  local name=$1 file=$2 status integrity
  status=$(curl --silent --show-error --retry 3 -o "$out/metadata" -w '%{http_code}' \
    "https://registry.npmjs.org/${name//\//%2f}/$version") || exit 1
  [[ $status != 404 ]] || return 1
  [[ $status == 200 ]] || { echo "npm read failed with HTTP $status" >&2; exit 1; }
  integrity="sha512-$(openssl dgst -sha512 -binary "$file" | openssl base64 -A)"
  jq -e --arg name "$name" --arg version "$version" --arg digest "$integrity" \
    '.name==$name and .version==$version and .dist.integrity==$digest' "$out/metadata" >/dev/null ||
    { echo "npm publication conflict for $name@$version" >&2; exit 1; }
}
for i in "${!packages[@]}"; do
  present "${packages[i]}" "${files[i]}" || continue
done
if [[ ${1:-} == --preflight ]]; then exit 0; fi
: "${NODE_AUTH_TOKEN:?publishing environment must provide NPM_TOKEN}"
for i in "${!packages[@]}"; do
  package=${packages[i]}
  file=${files[i]}
  if ! present "$package" "$file"; then
    npm publish "$file" --provenance --access public --tag staging
    # npm can acknowledge the write minutes before the version is readable.
    # Retry only the digest check, never the publication.
    # Check every five seconds for one minute, then every 15 for 14 more.
    for attempt in {1..68}; do
      if present "$package" "$file"; then continue 2; fi
      if (( attempt <= 12 )); then sleep 5; else sleep 15; fi
    done
    present "$package" "$file" || {
      echo "npm accepted $package@$version but it is still processing. Check visibility before resuming this release." >&2
      exit 1
    }
  fi
done
install_pinned() {
  local specs=() name
  for name in @komnet/{protocol,core,daemon,mcp} komnet; do specs+=("$name@$version"); done
  env -u NODE_AUTH_TOKEN npm install --prefix "$prefix" --ignore-scripts --no-audit --no-fund "${specs[@]}" || return 1
  test "$(env -u NODE_AUTH_TOKEN "$prefix/node_modules/.bin/komnet" --version)" = "$version"
}
for _ in {1..12}; do
  if install_pinned; then ok=true; break; fi
  sleep 5
done
[[ ${ok:-false} == true ]] || exit 1
(
  cd "$prefix"
  env -u NODE_AUTH_TOKEN node --input-type=module -e '
    for (const pkg of ["@komnet/protocol","@komnet/core","@komnet/daemon","@komnet/mcp","komnet"]) {
      if (!Object.keys(await import(pkg)).length) throw new Error(pkg);
    }'
)
latest() {
  npm view "$1@$version" dist-tags --json | jq -er '
    if type == "object" then .latest // "" else error("invalid npm tags") end'
}
for name in "${packages[@]}"; do
  current=$(latest "$name")
  if [[ $current != "$version" ]]; then
    jq -ne --arg current "$current" --arg version "$version" '
      def parts: split(".") | map(tonumber);
      $current == "" or (($current|parts) < ($version|parts))' >/dev/null
    npm dist-tag add "$name@$version" latest
    for _ in {1..12}; do
      current=$(latest "$name")
      if [[ $current == "$version" ]]; then break; fi
      sleep 5
    done
    test "$current" = "$version"
  fi
done
unset NODE_AUTH_TOKEN
cd "$out"
for _ in {1..12}; do
  if npm install -g --prefix "$out/global" --ignore-scripts --no-audit --no-fund komnet &&
     [[ $("$out/global/bin/komnet" --version) == "$version" ]]; then
    exit 0
  fi
  sleep 5
done
echo "Latest npm client did not resolve to $version" >&2
exit 1
