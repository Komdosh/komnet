#!/bin/bash
# This step has read access only. The candidate reaches the matrix in a Git bundle.
set -euo pipefail
out=${1:?scratch directory}
mkdir -p "$out"
exec 3>>"${GITHUB_OUTPUT:?}"
stop() { echo "$1"; echo "release=false" >&3; exit 0; }
[[ ${GITHUB_REF:?} == refs/heads/main && $(git branch --show-current) == main ]] || exit 1
base=$(git rev-parse HEAD)
[[ $base == "${GITHUB_SHA:?}" && -z $(git status --porcelain) ]] || exit 1
[[ $(git log -1 --format=%s) != "chore(release):"* ]] || stop "Already a release commit"
cargo xtask version --check | tee "$out/decision.json"
previous=$(jq -er .lastTag "$out/decision.json")
current=$(jq -er .current "$out/decision.json")
[[ $previous == "v$current" && $previous == "$(git tag --list 'v*' --sort=-v:refname | sed -n '1p')" ]] || exit 1
manual=${MANUAL_VERSION:-}
if [[ $previous == v2.0.0 && -z $manual ]]; then
  stop "The first Rust release requires manual dispatch with version 2.1.0"
fi
if [[ -z $manual ]]; then
  if jq -e .requiresManual "$out/decision.json" >/dev/null; then
    echo "Breaking changes require an explicit version" >&2
    exit 1
  fi
  jq -e .releasable "$out/decision.json" >/dev/null || stop "No release required"
  version=$(jq -er .next "$out/decision.json")
else
  [[ ${GITHUB_EVENT_NAME:?} == workflow_dispatch ]] || exit 1
  version=$manual
fi
bash "$(dirname "$0")/continuity.sh" "$previous" "$version"
cargo xtask version --apply "$version"
cargo xtask version --verify "$version"
git diff --check
git diff --name-only | LC_ALL=C sort >"$out/edits"
printf '%s\n' Cargo.toml Cargo.lock CHANGELOG.md server.json \
  plugins/{codex,codex-gateway}/.codex-plugin/plugin.json \
  packages/{protocol,core,daemon,mcp,cli}/package.json | LC_ALL=C sort | diff -u - "$out/edits"
git diff --binary >"$out/changes.patch"
git add -u
git -c user.name=github-actions -c user.email=github-actions@users.noreply.github.com \
  commit -m "chore(release): $version"
sha=$(git rev-parse HEAD)
tree=$(git rev-parse 'HEAD^{tree}')
cargo xtask version --notes "$version" >"$out/notes"
test -s "$out/notes"
git bundle create "$out/release.bundle" refs/heads/main "^$base"
git bundle verify "$out/release.bundle"
jq -n --arg base "$base" --arg sha "$sha" --arg tree "$tree" --arg version "$version" \
  --argjson dry "${DRY_RUN:-false}" '{base:$base,sha:$sha,tree:$tree,version:$version,dry:$dry}' >"$out/candidate.json"
if [[ $previous == v2.0.0 && ${DRY_RUN:-false} == false ]]; then
  run=${DRY_RUN_ID:?provide the successful dry run ID for the first Rust release}
  [[ $run =~ ^[0-9]+$ ]] || exit 1
  gh run view "$run" --json conclusion,headSha,workflowName |
    jq -e --arg base "$base" '.conclusion=="success" and .headSha==$base and .workflowName=="Auto Release"' >/dev/null
  gh run download "$run" -n release-tree -D "$RUNNER_TEMP/previous"
  jq -e --arg base "$base" --arg tree "$tree" --arg version "$version" \
    '.dry==true and .base==$base and .tree==$tree and .version==$version' \
    "$RUNNER_TEMP/previous/candidate.json" >/dev/null
fi
printf 'release=true\nsha=%s\nversion=%s\n' "$sha" "$version" >&3
