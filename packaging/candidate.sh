#!/bin/sh
# A skipped dependency is not a successful check.
set -eu
[ "$#" = 4 ] || exit 1
for outcome in "$@"; do
  if [ "$outcome" != success ]; then
    printf 'Candidate blocked by %s\n' "$outcome" >&2
    exit 1
  fi
done
