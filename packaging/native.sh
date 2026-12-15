#!/bin/bash
# Keep the entire native toolchain independent of npm on hosts with Node preinstalled.
set -euo pipefail
[[ $# == 1 ]] || exit 2
target=$1
tools=$(mktemp -d)
trap 'rm -rf "$tools"' EXIT
selected=()
IFS=: read -r -a search <<< "$PATH"
for dir in "${search[@]}"; do
  [[ -d "$dir" ]] || continue
  if [[ -x "$dir/node" || -x "$dir/npm" || -x "$dir/tsc" || -x "$dir/pnpm" || -x "$dir/nodejs" ]]; then
    filtered="$tools/${#selected[@]}"
    mkdir "$filtered"
    for file in "$dir"/*; do
      [[ -f "$file" && -x "$file" ]] || continue
      case "${file##*/}" in node|nodejs|npm|npx|corepack|tsc|pnpm|yarn) continue ;; esac
      ln -s "$file" "$filtered/"
    done
    selected+=("$filtered")
  else
    selected+=("$dir")
  fi
done
PATH=$(IFS=:; echo "${selected[*]}")
export PATH
for command in node nodejs npm pnpm tsc; do
  if command -v "$command"; then echo "$command present in native gate" >&2; exit 1; fi
done
rustc -vV
git --version
cargo xtask verify-native
case "$target" in
  darwin-*) cargo xtask package "$target" ;;
  linux-*) bash packaging/linux.sh "$target" ;;
  *) exit 2 ;;
esac
if [[ -n ${KOMNET_REFERENCE:-} ]]; then
  cargo run --locked -p komnet-compat --example interop -- "$KOMNET_REFERENCE" "$PWD/dist-bin/komnet"
fi
git diff --exit-code
