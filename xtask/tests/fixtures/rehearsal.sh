#!/bin/bash
# This test runs in a newly generated Git repository. The network clients
# below are fixtures. The version calculation, commit, bundle and push are real.
set -euo pipefail
trap 'echo "Rehearsal failed on line $LINENO" >&2' ERR
[[ . -ef "${FIXTURE:?}" && ${GIT_ALLOW_PROTOCOL:?} == file ]] || exit 1
export GITHUB_REPOSITORY=Komdosh/komnet GITHUB_REF=refs/heads/main GITHUB_EVENT_NAME=workflow_dispatch
export GITHUB_OUTPUT="$HOME/outputs" GITHUB_RUN_ID=123 RUN=123 DRY_RUN=true
export NODE_AUTH_TOKEN=fixture
mkdir -p "$HOME/tools" "$HOME/assets" "$HOME/registry"
cat >"$HOME/tools/cargo" <<'SCRIPT'
#!/bin/bash
set -eu
case "$1 ${2:-}" in
  "xtask version") shift; exec "$EXEC" "$@" ;;
  "xtask assemble") test "$4" = 123 ;;
  "run --locked") test "$7" = interop || test "$6" = interop ;;
  *) exec "$CARGO_REAL" "$@" ;;
esac
SCRIPT
cat >"$HOME/tools/gh" <<'SCRIPT'
#!/bin/bash
set -eu
case "$1 ${2:-}" in
  "api "*)
    test "${!#}" = --paginate
    echo '[{"tag_name":"v3.0.0-beta.1","id":999}]'
    if [[ ${NEWER_RELEASE:-} == yes ]]; then
      echo '[{"tag_name":"v2.1.1","id":124}]'
    elif [[ -f $HOME/body && !( -f $HOME/draft && ${READ_ONLY:-} == yes ) ]]; then
      echo '[{"tag_name":"v2.1.0","id":123}]'
    else echo '[]'; fi ;;
  "run view")
    jq -cn --arg base "$GITHUB_SHA" '{conclusion:"success",headSha:$base,workflowName:"Auto Release"}' ;;
  "run download")
    mkdir -p "${!#}"
    if [[ $3 == 100 ]]; then jq '.tree="changed"' "$HOME/dry/candidate.json" >"${!#}/candidate.json"
    else cp "$HOME/dry/candidate.json" "${!#}/"; fi ;;
  "release create") cp "${!#}" "$HOME/body"; touch "$HOME/draft"; echo create >>"$HOME/events" ;;
  "release edit")
    if [[ $4 == --notes-file ]]; then
      cp "$5" "$HOME/body"
      echo complete >>"$HOME/events"
    else rm "$HOME/draft"; fi ;;
  "release upload")
    if [[ -f $HOME/interrupt && ${4##*/} == SHA256SUMS ]]; then exit 39; fi
    test ! -f "$HOME/assets/${4##*/}"; cp "$4" "$HOME/assets/"; echo upload >>"$HOME/events" ;;
  "release download") cp "$HOME/assets/"* "${!#}/" ;;
  "release view")
    draft=false
    [[ ! -f $HOME/draft ]] || draft=true
    ls "$HOME/assets" | jq -Rs --rawfile body "$HOME/body" --argjson draft "$draft" \
      '{body:$body,isDraft:$draft,assets:(split("\n")|map(select(.!="")|{name:.})),url:"fixture"}' ;;
  *) exit 30 ;;
esac
SCRIPT
cat >"$HOME/tools/npm" <<'SCRIPT'
#!/bin/bash
set -eu
case "$1" in
  publish)
    [[ $* == *"--provenance --access public --tag staging" ]] || exit 1
    name=$(tar -xOzf "$2" package/package.json|jq -r .name)
    file="$HOME/registry/${name//\//%2f}"
    if [[ $name == @komnet/core && -f $HOME/fail ]]; then exit 13; fi
    test ! -e "$file"
    integrity="sha512-$(openssl dgst -sha512 -binary "$2" | openssl base64 -A)"
    jq -n --arg name "$name" --arg digest "$integrity" '{name:$name,version:"2.1.0",dist:{integrity:$digest}}' >"$file"
    echo "$name" >>"$HOME/published" ;;
  install)
    if [[ $2 == -g ]]; then dir="$4/bin"; else dir="$3/node_modules/.bin"; fi
    mkdir -p "$dir"
    cp "$HOME/komnet" "$dir/" ;;
  view)
    if grep -Fqx "${2%@*}" "$HOME/stable"; then echo '{"latest":"2.1.0"}'; else echo '{"staging":"2.1.0"}'; fi ;;
  dist-tag) echo "${3%@*}" >>"$HOME/stable" ;;
  *) exit 31 ;;
esac
SCRIPT
cat >"$HOME/tools/node" <<'SCRIPT'
#!/bin/sh
test "$1" = --input-type=module
SCRIPT
cat >"$HOME/tools/npx" <<'SCRIPT'
#!/bin/sh
test "$*" = "komnet mcp" || exit 32
cat >/dev/null
jq -n '{result:{serverInfo:{version:"2.1.0"}}},{result:{tools:[range(18)]}}'
SCRIPT
cat >"$HOME/tools/sleep" <<'SCRIPT'
#!/bin/sh
set -eu
case "$*" in 5|15) ;; *) exit 1 ;; esac
echo "$1" >>"$HOME/registry-sleeps"
SCRIPT
cat >"$HOME/tools/curl" <<'SCRIPT'
#!/bin/bash
set -eu
url=${!#}
case "$url" in
  *install.sh) cat install.sh ;;
  *install.ps1) cat install.ps1 ;;
  *mcp-publisher*) cat "$HOME/mock.tar.gz" ;;
  *)
    if [[ $url == https://registry.npmjs.org/* ]]; then
      name=${url#https://registry.npmjs.org/}
      src="$HOME/registry/${name%/*}"
      if [[ $name == @komnet%2fcore/2.1.0 && -f $src && -f $HOME/processing ]]; then
        echo 404
        exit 0
      fi
      # npm may accept a publish before serving the new version. Exercise
      # over ten minutes of missing reads without sleeping in the test.
      if [[ $name == @komnet%2fdaemon/2.1.0 && -f $src ]]; then
        attempts=0
        if [[ -f $HOME/lag ]]; then attempts=$(cat "$HOME/lag"); fi
        if (( attempts < 51 )); then
          echo $((attempts + 1)) >"$HOME/lag"
          echo 404
          exit 0
        fi
      fi
    else src="$HOME/mcp"; fi
    while [[ $1 != -o ]]; do shift; done
    if [[ -f "$src" ]]; then cp "$src" "$2"; echo 200; else echo 404; fi ;;
esac
SCRIPT
cat >"$HOME/mcp-publisher" <<'SCRIPT'
#!/bin/bash
set -eu
case "$*" in
  "login github-oidc") ;;
  publish) test ! -f "$HOME/mcp"; cp server.json "$HOME/mcp"; echo mcp >>"$HOME/events" ;;
  *) exit 33 ;;
esac
SCRIPT
cat >"$HOME/komnet" <<'SCRIPT'
#!/bin/bash
set -eu
case "$1" in
  --version) echo 2.1.0 ;;
  init)
    test "$GIT_AUTHOR_NAME" = "Release smoke"
    test "$GIT_COMMITTER_EMAIL" = smoke@example.invalid
    test "$GIT_CONFIG_GLOBAL" = /dev/null
    test "$GIT_ALLOW_PROTOCOL" = file ;;
  doctor|room) ;;
  *) exit 34 ;;
esac
SCRIPT
echo 'fixture installer' > install.ps1
cat > install.sh <<'SCRIPT'
#!/bin/sh
mkdir -p "$HOME/.local/bin"
cp "$RUNNER_TEMP/komnet" "$HOME/.local/bin/"
SCRIPT
chmod +x "$HOME/komnet" "$HOME/mcp-publisher" "$HOME/tools/"*
tar -czf "$HOME/mock.tar.gz" -C "$HOME" mcp-publisher
rm "$HOME/mcp-publisher"
export PATH="$HOME/tools:$PATH"
for mock in gh curl npm npx node cargo sleep; do [[ $(command -v "$mock") == "$HOME/tools/$mock" ]] || exit 1; done
sed 's,example.invalid/repo,github.com/Komdosh/komnet,g' CHANGELOG.md >"$HOME/changes"
cp "$HOME/changes" CHANGELOG.md
echo dist-bin/ >.gitignore
git add .
git commit -qm "feat: native client"
git init --quiet --bare --initial-branch=main "$HOME/origin"
git remote add origin "$HOME/origin"
git push -q origin main --tags
GITHUB_SHA=$(git rev-parse HEAD)
export GITHUB_SHA
bash "$SCRIPTS/prepare.sh" "$HOME/hold"
grep -q 'release=false' "$GITHUB_OUTPUT"
MANUAL_VERSION=2.1.0 bash "$SCRIPTS/prepare.sh" "$HOME/dry"
export TAG=v2.1.0 VERSION=2.1.0
SHA=$(git rev-parse HEAD)
export SHA
bundle=$HOME/dry/release.bundle
[[ $(git --git-dir="$HOME/origin" rev-parse main) == "$GITHUB_SHA" ]] || exit 1
if bash "$SCRIPTS/tag.sh" "$bundle"; then exit 41; fi
[[ -z $(git --git-dir="$HOME/origin" tag --list "$TAG") ]] || exit 1
export DRY_RUN=false
# Exercise a fresh checkout for the real dispatch, including a rejected
# attempt with the wrong dry-run tree.
git clone -q "$HOME/origin" "$HOME/mismatch"
if (cd "$HOME/mismatch" && DRY_RUN_ID=100 MANUAL_VERSION=2.1.0 bash "$SCRIPTS/prepare.sh" "$HOME/bad"); then exit 48; fi
git clone -q "$HOME/origin" "$HOME/real"
cd "$HOME/real"
DRY_RUN_ID=101 MANUAL_VERSION=2.1.0 bash "$SCRIPTS/prepare.sh" "$HOME/verified"
test "$(jq -r .tree "$HOME/verified/candidate.json")" = "$(jq -r .tree "$HOME/dry/candidate.json")"
SHA=$(git rev-parse HEAD)
bundle=$HOME/verified/release.bundle
git --git-dir="$HOME/origin" update-ref refs/heads/main "$(git rev-parse 'v2.0.0^{commit}')"
if bash "$SCRIPTS/tag.sh" "$bundle"; then exit 42; fi
[[ -z $(git --git-dir="$HOME/origin" tag --list "$TAG") ]] || exit 1
git tag -d "$TAG"
git --git-dir="$HOME/origin" update-ref refs/heads/main "$GITHUB_SHA"
bash "$SCRIPTS/tag.sh" "$bundle"
[[ $(git --git-dir="$HOME/origin" rev-parse "$TAG^{commit}") == "$SHA" ]] || exit 1
if bash "$SCRIPTS/tag.sh" "$bundle"; then exit 43; fi
git fetch -q origin main
bash "$SCRIPTS/resolve.sh"
grep -q 'build=true' "$GITHUB_OUTPUT"
VERIFIED_SHA="$SHA" bash "$SCRIPTS/resolve.sh"
grep -q 'build=false' "$GITHUB_OUTPUT"
if VERIFIED_SHA=bad bash "$SCRIPTS/resolve.sh"; then exit 44; fi
mkdir -p dist-bin/{release,npm} "$HOME/package"
for cpu in linux-x64 linux-arm64 darwin-arm64 darwin-x64; do
  tar -czf "dist-bin/release/komnet-$TAG-$cpu.tar.gz" -C "$HOME" komnet
done
cp "$HOME/komnet" "$HOME/komnet.exe"
for cpu in windows-x64 windows-arm64; do
  tar -czf "dist-bin/release/komnet-$TAG-$cpu.tar.gz" -C "$HOME" komnet.exe
done
cp install.sh install.ps1 dist-bin/release/
(cd dist-bin/release && shasum -a 256 ./*.tar.gz >SHA256SUMS)
for name in @komnet/komnet-{win32-{x64,arm64},darwin-{x64,arm64},linux-{x64,arm64}-{gnu,musl}} @komnet/{protocol,core,daemon,mcp} komnet; do
  jq -n --arg n "$name" '{name:$n,version:"2.1.0"}' >"$HOME/package/package.json"
  stem=${name#@}
  tar -czf "dist-bin/npm/${stem//\//-}-2.1.0.tgz" -C "$HOME" package
done
(cd dist-bin/npm && shasum -a 512 ./*.tgz >SHA512SUMS)
cp dist-bin/npm/SHA512SUMS "$HOME/checksums"
sed '2d' "$HOME/checksums" >dist-bin/npm/SHA512SUMS
head -1 "$HOME/checksums" >>dist-bin/npm/SHA512SUMS
if bash "$SCRIPTS/github.sh"; then exit 49; fi
cp "$HOME/checksums" dist-bin/npm/SHA512SUMS
echo '{"name":"komnet","version":"2.1.0","dist":{"integrity":"conflict"}}' >"$HOME/registry/komnet"
if bash "$SCRIPTS/github.sh"; then exit 50; fi
if bash "$SCRIPTS/npm.sh"; then exit 51; fi
[[ ! -e $HOME/body && ! -e $HOME/published ]] || exit 1
rm "$HOME/registry/komnet"
touch "$HOME/interrupt"
if bash "$SCRIPTS/github.sh"; then exit 52; fi
test -f "$HOME/draft"
test "$(grep -c upload "$HOME/events")" -eq 6
READ_ONLY=yes GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"
test "$(tail -1 "$GITHUB_OUTPUT")" = run=456
VERIFIED_SHA="$SHA" GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"
test "$(tail -1 "$GITHUB_OUTPUT")" = run=123
rm "$HOME/interrupt"
mv "$HOME/publication" "$HOME/interrupted"
bash "$SCRIPTS/github.sh"
if NODE_AUTH_TOKEN="" bash "$SCRIPTS/npm.sh"; then exit 55; fi
test ! -e "$HOME/published"
touch "$HOME/fail" "$HOME/stable"
if bash "$SCRIPTS/npm.sh"; then exit 45; fi
[[ $(wc -l <"$HOME/published") -eq 9 && ! -s $HOME/stable ]] || exit 1
git switch main
echo change > fix
git add fix
git commit -qm "fix: correct native result"
next=$(git rev-parse HEAD)
if GITHUB_SHA="$next" bash "$SCRIPTS/prepare.sh" "$HOME/early"; then exit 46; fi
git checkout --detach "$TAG"
GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"
[[ $(tail -1 "$GITHUB_OUTPUT") == run=123 ]] || exit 1
rm "$HOME/fail"
mv "$HOME/publication" "$HOME/first"
bash "$SCRIPTS/github.sh"
# A delayed write must stop promotion at the deadline. Once it is readable,
# recovery must verify the published bytes and continue without a second write.
touch "$HOME/processing"
if bash "$SCRIPTS/npm.sh" 2>"$HOME/timeout"; then exit 65; fi
grep -Fq 'npm accepted @komnet/core@2.1.0 but it is still processing' "$HOME/timeout"
test "$(wc -l <"$HOME/published")" -eq 10
test ! -s "$HOME/stable"
test "$(wc -l <"$HOME/registry-sleeps")" -eq 68
test "$(awk '{ sum += $1 } END { print sum }' "$HOME/registry-sleeps")" -eq 900
rm "$HOME/processing" "$HOME/registry-sleeps"
bash "$SCRIPTS/npm.sh"
test "$(cat "$HOME/lag")" -eq 51
test "$(wc -l <"$HOME/registry-sleeps")" -eq 51
test "$(head -12 "$HOME/registry-sleeps" | grep -cx 5)" -eq 12
test "$(tail -39 "$HOME/registry-sleeps" | grep -cx 15)" -eq 39
# Untrusted bytes must fail before publisher extraction or invocation.
if bash "$SCRIPTS/mcp.sh"; then exit 61; fi
test ! -e "$HOME/mcp-publisher"
test ! -e "$HOME/mcp"
# Swap only the digest for this local publisher and exercise the real check.
digest=$(shasum -a 256 "$HOME/mock.tar.gz" | cut -d' ' -f1)
sed "s/^  publisher_digest=.*/  publisher_digest=$digest/" "$SCRIPTS/mcp.sh" >"$HOME/mock-publish.sh"
bash "$HOME/mock-publish.sh"
[[ $(wc -l <"$HOME/published") -eq 13 && $(wc -l <"$HOME/stable") -eq 13 ]] || exit 1
diff -u "$HOME/published" "$HOME/stable"
[[ $(tail -1 "$HOME/published") == komnet ]] || exit 1
[[ $(grep -c upload "$HOME/events") == 9 && $(grep -c mcp "$HOME/events") == 1 ]] || exit 1
mv "$HOME/publication" "$HOME/completed"
bash "$SCRIPTS/github.sh"
bash "$SCRIPTS/npm.sh"
bash "$SCRIPTS/mcp.sh"
test "$(wc -l <"$HOME/published")" -eq 13
test "$(wc -l <"$HOME/stable")" -eq 13
test "$(grep -c upload "$HOME/events")" -eq 9
test "$(grep -c mcp "$HOME/events")" -eq 1
test "$(grep -c complete "$HOME/events")" -eq 1
test "$(grep -c '^<!-- komnet-complete ' "$HOME/body")" -eq 1
echo drift >"$HOME/assets/install.sh"
mv "$HOME/publication" "$HOME/second"
if bash "$SCRIPTS/github.sh"; then exit 47; fi
git clone -q "$HOME/origin" "$HOME/manual"
(
  cd "$HOME/manual"
  GITHUB_SHA=$(git rev-parse HEAD)
  : >"$GITHUB_OUTPUT"
  bash "$SCRIPTS/prepare.sh" "$HOME/loop"
  grep -q '^release=false$' "$GITHUB_OUTPUT"
  echo "clarification" > README.md
  git add README.md
  git commit -qm "docs: update example"
  GITHUB_SHA=$(git rev-parse HEAD)
  : >"$GITHUB_OUTPUT"
  bash "$SCRIPTS/prepare.sh" "$HOME/no-op"
  grep -q '^release=false$' "$GITHUB_OUTPUT"
  git commit -q --allow-empty -m "feat!: require explicit version"
  GITHUB_SHA=$(git rev-parse HEAD)
  if bash "$SCRIPTS/prepare.sh" "$HOME/stop"; then exit 56; fi
  MANUAL_VERSION=2.2.0 DRY_RUN=true bash "$SCRIPTS/prepare.sh" "$HOME/minor"
  cargo xtask version --verify 2.2.0
)
git switch main
GITHUB_SHA="$next" DRY_RUN=true bash "$SCRIPTS/prepare.sh" "$HOME/patch"
grep -q 'version=2.1.1' "$GITHUB_OUTPUT"
cargo xtask version --verify 2.1.1
git tag -a v2.1.1 -m "patch"
git push -q origin main --tags
cp "$HOME/body" "$HOME/complete"
grep -v '^<!-- komnet-complete ' "$HOME/complete" >"$HOME/body"
if TAG=v2.1.1 GITHUB_EVENT_NAME=push bash "$SCRIPTS/resolve.sh"; then exit 57; fi
if TAG=v2.1.1 bash "$SCRIPTS/resolve.sh"; then exit 58; fi
git checkout --detach "$TAG"
if GITHUB_EVENT_NAME=push bash "$SCRIPTS/resolve.sh"; then exit 59; fi
VERIFIED_SHA="$SHA" bash "$SCRIPTS/resolve.sh"
test "$(tail -1 "$GITHUB_OUTPUT")" = run=123
# The original run can also stop after tagging but before creating the
# draft. A manual recovery must build and verify this tag again.
mv "$HOME/body" "$HOME/incomplete"
: >"$GITHUB_OUTPUT"
READ_ONLY=yes GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"
grep -q '^build=true$' "$GITHUB_OUTPUT"
test "$(tail -1 "$GITHUB_OUTPUT")" = run=456
if VERIFIED_SHA="$SHA" GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"; then exit 62; fi
if NEWER_RELEASE=yes VERIFIED_SHA="$SHA" FRESH_BUILD=true GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"; then exit 63; fi
if GITHUB_EVENT_NAME=push VERIFIED_SHA="$SHA" FRESH_BUILD=true GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"; then exit 64; fi
: >"$GITHUB_OUTPUT"
VERIFIED_SHA="$SHA" FRESH_BUILD=true GITHUB_RUN_ID=456 bash "$SCRIPTS/resolve.sh"
grep -q '^build=false$' "$GITHUB_OUTPUT"
test "$(tail -1 "$GITHUB_OUTPUT")" = run=456
mv "$HOME/incomplete" "$HOME/body"
cp "$HOME/complete" "$HOME/body"
if bash "$SCRIPTS/resolve.sh"; then exit 60; fi
git checkout --detach v2.1.1
TAG=v2.1.1 GITHUB_EVENT_NAME=push bash "$SCRIPTS/resolve.sh"
