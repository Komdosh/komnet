#!/bin/bash
set -euo pipefail
[[ ${GITHUB_REPOSITORY:?} == Komdosh/komnet && ${TAG:?} =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
version=${TAG#v}
sha=$(git rev-parse --verify "refs/tags/$TAG^{commit}")
[[ $sha == "$(git rev-parse HEAD)" ]] || exit 1
git merge-base --is-ancestor "$sha" refs/remotes/origin/main
tags=$(git tag --list 'v*' --sort=-v:refname | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$')
previous=$(printf '%s\n' "$tags" | awk -v tag="$TAG" 'found {print; exit} $0==tag {found=1}')
bash "$(dirname "$0")/continuity.sh" "$previous" "$version"
cargo xtask version --verify "$version"
cargo xtask version --notes "$version" >"$RUNNER_TEMP/notes"
test -s "$RUNNER_TEMP/notes"
build=true
run=${GITHUB_RUN_ID:?}
if [[ -n ${VERIFIED_SHA:-} ]]; then
  [[ $VERIFIED_SHA == "$sha" ]] || exit 1
  build=false
fi
# A draft or public release pins the exact run for recovery. Never mix a
# newly built tarball with artifacts from an earlier partial publication.
releases=$(gh api "repos/$GITHUB_REPOSITORY/releases?per_page=100" --paginate |
  jq -sc 'add | map(.tag_name)')
existing=$(jq -r --arg tag "$TAG" '.[] | select(.==$tag)' <<<"$releases")
if [[ $TAG != "$(head -1 <<<"$tags")" ]]; then
  # A newer tag may already exist without having published anything. Only
  # explicit recovery may finish the older tag, never displace a release.
  [[ ${GITHUB_EVENT_NAME:?} == workflow_dispatch ]] || exit 1
  while read -r newer; do
    if [[ $newer == "$TAG" ]]; then break; fi
    jq -e --arg tag "$newer" 'index($tag)==null' <<<"$releases" >/dev/null
  done <<<"$tags"
  # With no draft there are no pinned artifacts. Only accept the completed
  # native and npm matrices from this manual run on the protected pass.
  if [[ -n ${VERIFIED_SHA:-} && -z $existing ]]; then
    test "${FRESH_BUILD:-false}" = true
  fi
fi
if [[ -n $existing ]]; then
  body=$(gh release view "$TAG" --json body)
  if [[ $TAG != "$(head -1 <<<"$tags")" ]]; then
    jq -e '.body|contains("<!-- komnet-complete ")|not' <<<"$body" >/dev/null
  fi
  run=$(printf '%s\n' "$body" |
    jq -er --arg sha "$sha" --arg tag "$TAG" '
      [.body|split("\n")[]|select(startswith("<!-- komnet-run "))|
       ltrimstr("<!-- komnet-run ")|rtrimstr(" -->")|fromjson] |
      select(length==1 and .[0].sha==$sha and .[0].tag==$tag) | .[0].run')
  [[ $run =~ ^[0-9]+$ ]] || exit 1
  build=false
fi
printf 'sha=%s\nbuild=%s\nrun=%s\n' "$sha" "$build" "$run" >>"${GITHUB_OUTPUT:?}"
