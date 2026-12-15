#!/bin/sh
# Install komnet from a release or build the selected source with locked Cargo dependencies.
# curl -fsSL https://github.com/Komdosh/komnet/releases/latest/download/install.sh | sh
set -eu

export GIT_TERMINAL_PROMPT=0
REPO=Komdosh/komnet
INSTALL_DIR="${KOMNET_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${KOMNET_VERSION:-latest}"
FROM_SOURCE="${KOMNET_FROM_SOURCE:-0}"

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

while [ $# -gt 0 ]; do
  case "$1" in
    --version)     VERSION="${2:?--version needs a value}"; shift 2 ;;
    --install-dir) INSTALL_DIR="${2:?--install-dir needs a value}"; shift 2 ;;
    --from-source) FROM_SOURCE=1; shift ;;
    -h|--help)
      cat <<'HELP'
usage: install.sh [--version vX.Y.Z] [--install-dir DIR] [--from-source]

KOMNET_VERSION      release tag (default latest, or main when building from source)
KOMNET_INSTALL_DIR  destination (default ~/.local/bin)
KOMNET_FROM_SOURCE  1 to build using Git and Cargo
HELP
      exit 0 ;;
    *) die "unknown option: $1" ;;
  esac
done

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Darwin) os=darwin ;;
    Linux)  os=linux ;;
    MINGW*|MSYS*|CYGWIN*)
      die "Windows is not packaged yet — no win32 artifact is published.
Use WSL, or build from source:  ./install.sh --from-source" ;;
    *) die "unsupported operating system: $os" ;;
  esac
  case "$arch" in
    arm64|aarch64) arch=arm64 ;;
    x86_64|amd64)  arch=x64 ;;
    *) die "unsupported architecture: $arch" ;;
  esac
  printf '%s-%s' "$os" "$arch"
}

resolve_version() {
  if [ "$VERSION" != latest ]; then
    printf 'v%s' "${VERSION#v}"
    return
  fi
  if have gh; then
    gh release view --repo "$REPO" --json tagName -q .tagName 2>/dev/null && return
  fi
  curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" \
    | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n1
}

check_tag() {
  case "$1" in *[!0-9.v]*) die "invalid release tag" ;; esac
  printf '%s\n' "$1" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || die "invalid release tag"
}

build_source() {
  have cargo || die "Cargo is required to build from source (https://rustup.rs)"
  if [ "$VERSION" = latest ]; then
    ref=main
    resolved=
  else
    resolved="$(resolve_version)"
    check_tag "$resolved"
    ref="$resolved"
  fi
  say "Building komnet from $ref"
  source_dir="$tmp/https"
  if ! git clone --quiet --depth 1 --branch "$ref" "https://github.com/$REPO.git" "$source_dir"; then
    source_dir="$tmp/ssh"
    git clone --quiet --depth 1 --branch "$ref" "git@github.com:$REPO.git" "$source_dir" \
      || die "could not clone $REPO at $ref — check your GitHub access"
  fi
  if [ -n "$resolved" ]; then
    git -C "$source_dir" describe --tags --exact-match --match "$resolved" >/dev/null \
      || die "checkout does not match $resolved"
  fi
  (cd "$source_dir" && cargo build --locked --release --target-dir "$tmp/build" -p komnet-cli --bin komnet) \
    || die "build failed"
  binary="$tmp/build/release/komnet"
}

download_release() {
  have curl || die "curl is required"
  resolved="$(resolve_version)" || die "could not resolve release"
  [ -n "$resolved" ] || die "no published release found. Try ./install.sh --from-source"
  check_tag "$resolved"
  archive="komnet-$resolved-$target.tar.gz"
  base="https://github.com/$REPO/releases/download/$resolved"
  say "Downloading $archive"
  curl -fsSL "$base/$archive" -o "$tmp/$archive" || die "download failed: $base/$archive"
  curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" || die "could not fetch SHA256SUMS"

  say "Verifying checksum"
  expected="$(awk -v name="$archive" 'NF==2 && $2==name {print $1}' "$tmp/SHA256SUMS")"
  [ -n "$expected" ] || die "$archive is not listed in SHA256SUMS"
  if have sha256sum; then digest="$(sha256sum "$tmp/$archive")"
  elif have shasum; then digest="$(shasum -a 256 "$tmp/$archive")"
  else die "need sha256sum or shasum to verify the download"
  fi
  [ "$expected" = "${digest%% *}" ] || die "CHECKSUM MISMATCH for $archive. Refusing to install."

  [ "$(tar -tzf "$tmp/$archive")" = komnet ] || die "expected a single komnet executable"
  binary="$tmp/komnet"
  tar -xOzf "$tmp/$archive" komnet > "$binary" || die "could not unpack komnet"
}

target="$(detect_target)"
have git || die "git 2.42+ is required"
git --version | awk -F '[ .]' '$3 > 2 || ($3 == 2 && $4 >= 42) {ok=1} END {exit !ok}' \
  || die "git 2.42+ is required"

case "$INSTALL_DIR" in /*) ;; *) INSTALL_DIR="$PWD/$INSTALL_DIR" ;; esac
tmp="$(mktemp -d)"
stage=
cleanup() {
  rm -rf "$tmp"
  if [ -n "$stage" ]; then rm -rf "$stage"; fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
if [ "$FROM_SOURCE" = 1 ]; then build_source; else download_release; fi

# Stage on the destination filesystem. A failed download, build, smoke or rename
# leaves the current executable in place. Old source installations keep their
# library tree and the launcher remains usable as komnet.previous.
mkdir -p "$INSTALL_DIR"
stage="$(mktemp -d "$INSTALL_DIR/.komnet-install.XXXXXXXX")"
install -m 0755 "$binary" "$stage/komnet"
reported="$("$stage/komnet" --version)" || die "candidate executable did not run"
[ -n "$reported" ] || die "candidate reported an empty version"
if [ -n "$resolved" ] && [ "$reported" != "${resolved#v}" ]; then
  die "expected $resolved, got $reported"
fi
dest="$INSTALL_DIR/komnet"
if [ -d "$dest" ] || [ -d "$dest.previous" ]; then die "destination is a directory"; fi
if [ -f "$dest" ] && ! cmp -s "$dest" "$stage/komnet"; then
  cp -p "$dest" "$stage/previous"
  mv -f "$stage/previous" "$dest.previous"
fi
mv -f "$stage/komnet" "$dest"
say "komnet installed to $dest"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) say "$INSTALL_DIR is not on your PATH. Add it:"
     say "  export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac
say "Next:  komnet init --repo <your-transport-repo-url>"
