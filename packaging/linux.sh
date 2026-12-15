#!/bin/bash
# Match the published Linux runtime minimum on the same CPU. The container
# receives the pinned compiler and a read-only registry cache, with no network.
set -euo pipefail
case "$1" in
  linux-x64) image=quay.io/pypa/manylinux_2_28_x86_64@sha256:a68affc83eb85ea2d53c3ae9a72166148da53633b0a0e78b09b4ada08d958f5e ;;
  linux-arm64) image=quay.io/pypa/manylinux_2_28_aarch64@sha256:daedec8eee37001857cff8e048a301ccb6b70ac8e3c7200b6c431a8748028e96 ;;
  *) exit 2 ;;
esac
cargo fetch --locked --target "$(rustc -vV | sed -n 's/^host: //p')"
docker run --rm --network none --user "$(id -u):$(id -g)" \
  -v "$PWD:/work" -w /work \
  -v "$(rustc --print sysroot):/rust:ro" \
  -v "${CARGO_HOME:-$HOME/.cargo}/registry:/registry:ro" \
  -e HOME=/tmp -e CARGO_HOME=/tmp/cargo -e CARGO_NET_OFFLINE=true \
  -e CARGO_TARGET_DIR=/work/target/glibc-2.28 -e GITHUB_RUN_ID \
  "$image" bash -euc '
    export PATH="/rust/bin:$PATH"
    mkdir -p "$CARGO_HOME"
    cp -R /registry "$CARGO_HOME/registry"
    test "$(getconf GNU_LIBC_VERSION)" = "glibc 2.28"
    cargo xtask package "$1"
    if [ "$2" = npm ]; then cargo build --locked --release -p komnet-node; fi
  ' bash "$1" "${2:-native}"
