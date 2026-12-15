#!/bin/bash
# Every entry point requires the immediately preceding Rust release to have
# finished all channels. The completed record must match its original run.
set -euo pipefail
previous=${1:?previous release tag}
if [[ $previous == v2.0.0 ]]; then
  test "${2:?first version}" = 2.1.0
  exit 0
fi
prior=$(git rev-parse --verify "refs/tags/$previous^{commit}")
git merge-base --is-ancestor "$prior" HEAD
gh release view "$previous" --json isDraft,body |
  jq -e --arg sha "$prior" --arg tag "$previous" '
    def record($marker):
      [.body | split("\n")[] | select(startswith($marker)) |
       ltrimstr($marker) | rtrimstr(" -->") | fromjson] | select(length==1) | .[0];
    record("<!-- komnet-run ") as $run |
    record("<!-- komnet-complete ") as $done |
    .isDraft==false and $run.sha==$sha and $run.tag==$tag and
    ($run.run|test("^[0-9]+$")) and
    ($run.nativeDigest|test("^[0-9a-f]{64}$")) and
    ($run.npmDigest|test("^[0-9a-f]{64}$")) and
    $done == ($run + {github:true,npm:true,mcp:true})' >/dev/null
