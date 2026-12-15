#!/bin/bash
set -euo pipefail
[[ ${GITHUB_REPOSITORY:?} == Komdosh/komnet && ${GITHUB_REF:?} == refs/heads/main ]] || exit 1
[[ ${DRY_RUN:?} == false ]] || exit 1
bundle=${1:?candidate bundle}
[[ ${SHA:?} =~ ^[0-9a-f]{40}$ && ${VERSION:?} =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
git bundle verify "$bundle"
git fetch "$bundle" refs/heads/main
[[ $(git rev-parse FETCH_HEAD) == "$SHA" && $(git rev-parse "$SHA^") == "${GITHUB_SHA:?}" ]] || exit 1
git checkout --detach "$SHA"
cargo xtask version --verify "$VERSION"
git -c user.name=github-actions -c user.email=github-actions@users.noreply.github.com \
  tag -a "v$VERSION" -m "komnet v$VERSION" "$SHA"
refs=$(git ls-remote --refs origin refs/heads/main "refs/tags/v$VERSION")
[[ $refs == "$GITHUB_SHA"$'\trefs/heads/main' ]] || { echo "main moved or tag already exists" >&2; exit 1; }
git push --atomic origin "$SHA:refs/heads/main" "refs/tags/v$VERSION:refs/tags/v$VERSION"
