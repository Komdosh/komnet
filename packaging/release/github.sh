#!/bin/bash
set -euo pipefail
[[ ${GITHUB_REPOSITORY:?} == Komdosh/komnet && ${TAG:?} =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
[[ $(git rev-parse HEAD) == "${SHA:?}" && $(git rev-parse "refs/tags/$TAG^{commit}") == "$SHA" ]] || exit 1
[[ ${RUN:?} =~ ^[0-9]+$ ]] || exit 1
version=${TAG#v}
out=${RUNNER_TEMP:?}/publication
mkdir -p "$out/download"
cargo xtask version --verify "$version"
cargo xtask version --notes "$version" >"$out/notes"
test -s "$out/notes"
link=$(grep -F "[$version]: " CHANGELOG.md | cut -d' ' -f2)
[[ $link == https://github.com/Komdosh/komnet/compare/*..."$TAG" ]] || exit 1
printf '\n[Full changelog](%s)\n' "$link" >>"$out/notes"
cp dist-bin/release/SHA256SUMS "$out/original"
cmp install.sh dist-bin/release/install.sh
cmp install.ps1 dist-bin/release/install.ps1
cargo xtask assemble dist-bin/release "$RUN"
cmp "$out/original" dist-bin/release/SHA256SUMS
# All channels must agree with the staged bytes before creating a draft.
bash "$(dirname "$0")/npm.sh" --preflight
bash "$(dirname "$0")/mcp.sh" --preflight
assets=(dist-bin/release/*.tar.gz dist-bin/release/SHA256SUMS dist-bin/release/install.sh dist-bin/release/install.ps1)
[[ ${#assets[@]} == 9 ]] || exit 1
shasum -a 256 "${assets[@]}" >"$out/native"
record=$(jq -cn --arg tag "$TAG" --arg sha "$SHA" --arg run "$RUN" \
  --arg nativeDigest "$(shasum -a 256 "$out/native" | cut -d' ' -f1)" \
  --arg npmDigest "$(shasum -a 256 dist-bin/npm/SHA512SUMS | cut -d' ' -f1)" \
  '{tag:$tag,sha:$sha,run:$run,nativeDigest:$nativeDigest,npmDigest:$npmDigest}')
printf '\n<!-- komnet-run %s -->\n' "$record" >>"$out/notes"
echo "$record" >"$out/record.json"
existing=$(gh api "repos/$GITHUB_REPOSITORY/releases?per_page=100" --paginate |
  jq -r --arg tag "$TAG" '.[] | select(.tag_name==$tag) | .id')
if [[ -z $existing ]]; then
  gh release create "$TAG" --draft --verify-tag --title "komnet $TAG" --notes-file "$out/notes"
fi
gh release view "$TAG" --json body,isDraft,assets >"$out/release"
jq -er .body "$out/release" | sed '/^<!-- komnet-complete /d' | sed '/^$/d' >"$out/server-notes"
sed '/^$/d' "$out/notes" | diff -u - "$out/server-notes"
draft=$(jq -r .isDraft "$out/release")
for file in "${assets[@]}"; do
  name=${file##*/}
  if ! jq -e --arg name "$name" '.assets|any(.name==$name)' "$out/release" >/dev/null; then
    [[ $draft == true ]] || exit 1
    gh release upload "$TAG" "$file"
  fi
done
gh release download "$TAG" -D "$out/download"
test "$(find "$out/download" -type f | wc -l)" -eq 9
for file in "${assets[@]}"; do cmp "$file" "$out/download/${file##*/}"; done
(
  cd "$out/download"
  shasum -a 256 --check SHA256SUMS
  for archive in *.tar.gz; do
    binary=komnet
    if [[ $archive == *-windows-* ]]; then binary=komnet.exe; fi
    [[ $(tar -tzf "$archive") == "$binary" ]] || exit 1
  done
)
if [[ $draft == true ]]; then gh release edit "$TAG" --draft=false --latest; fi
gh release view "$TAG" --json url,isDraft | jq -e 'select(.isDraft==false) | .url'
for selector in "download/$TAG" latest/download; do
  curl -fsSL --retry 5 --retry-all-errors "https://github.com/$GITHUB_REPOSITORY/releases/$selector/install.sh" >"$out/installer"
  cmp install.sh "$out/installer"
  curl -fsSL --retry 5 --retry-all-errors "https://github.com/$GITHUB_REPOSITORY/releases/$selector/install.ps1" >"$out/installer.ps1"
  cmp install.ps1 "$out/installer.ps1"
  dir=$(mktemp -d)
  if [[ $selector == latest/download ]]; then pin=latest; else pin=$TAG; fi
  HOME="$dir" KOMNET_VERSION="$pin" env -u GH_TOKEN sh "$out/installer"
  installed="$dir/.local/bin/komnet"
  [[ $("$installed" --version) == "$version" ]] || exit 1
  env -u GH_TOKEN cargo run --locked -p komnet-compat --example interop -- "$RUNNER_TEMP/komnet-v2.0.0-linux-x64.tar.gz" "$installed" rust-rust
done
