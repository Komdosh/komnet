# Rust build and release runbook

[Plan](plan.md) · [Checklist](todo.md) · [Compatibility inventory](parity.md)

The [CI](../.github/workflows/ci.yml), [Auto Release](../.github/workflows/autorelease.yml)
and [Release](../.github/workflows/release.yml) workflows share the native and npm build jobs.
The [original workflows](https://github.com/Komdosh/komnet/tree/9777e30471413235f4e1c09dad0b36772ddedaf8/.github/workflows)
remain available for reference. Candidate jobs have read-only access. Only the tag job and
the publication job can modify remote refs or publish artifacts.

## 1. Build once per platform and verify the result

The pinned compiler in `rust-toolchain.toml` matches the minimum in Cargo metadata.
Commit `Cargo.lock` with dependency changes. Run these checks from the Git root.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo build --locked --release -p komnet-cli --bin komnet
cargo test --locked --workspace --all-features
cargo xtask verify
cargo xtask package
```

`verify` must aggregate formatting, lint, locked builds, tests, documentation and manifest
checks, ShellCheck, version agreement and the clean-environment binary smoke test. Keep npm
bindings behind a separate target. Provide `cargo xtask verify-native` for the identical native
checks on a host without Node, npm, pnpm or a TypeScript compiler. Build the actual binary before
any process tests. Keep `dist-bin/komnet` available for existing packaging consumers.

| Archive suffix | Rust target                 | Native runner in current workflow |
| -------------- | --------------------------- | --------------------------------- |
| `linux-x64`    | `x86_64-unknown-linux-gnu`  | `ubuntu-latest`                   |
| `linux-arm64`  | `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm`                |
| `darwin-x64`   | `x86_64-apple-darwin`       | `macos-15-intel`                  |
| `darwin-arm64` | `aarch64-apple-darwin`      | `macos-15`                        |
| `windows-x64` | `x86_64-pc-windows-msvc` | `windows-2025` |
| `windows-arm64` | `aarch64-pc-windows-msvc` | `windows-11-arm` |

Validate runner availability and actual CPU on each rehearsal. Pin deployment floors from
known-working machines. Build against a compatible Linux sysroot and test on the oldest supported
runtime. Inspect dynamic dependencies, executable modes and macOS signing. Keep SQLite bundled.
A cross-compiled artifact still needs a native smoke run. Additional npm targets do not change
the four existing GitHub asset names.

## 2. CI on pull requests, main pushes and manual dispatch

- Keep read-only CI, per-ref cancellation, Linux and macOS real-Git checks and Git 2.42+
  preflight. Compare with the archived Node 24/26 results in the migration log. Publish
  failures, test events, parity results, runner versions, artifact digests and metrics as CI
  artifacts. Use temporary homes, Git identities, local remotes and inert notifiers.
- Run the pinned compiler and declared minimum, rustfmt, Clippy, workspace tests, all native
  targets, dependency/license checks, workflow validation, ShellCheck and link checks. Prove a
  **fresh** clone passes native verification with Node absent. Keep npm and Node-API tests in a
  separate Linux, macOS and Windows Node 24/26 matrix.
- Use the published v2.0.0 assets with recorded digests for mixed-version jobs. Keep old source
  reference builds isolated during development. After deletion, compare against pinned binaries,
  registry packages and data fixtures only. Reject missing expected tests and skipped targets.
- Rehearse all six release builds, archive extraction, installer, package loads and MCP
  introspection before merging the cutover. Use the same reusable jobs as publication with
  writes disabled. Exercise broken inputs too. A missing target, stale metadata, bad digest,
  malformed release notes or wrong architecture must fail before publication.
- Move Dependabot to Cargo, retained npm dependencies and GitHub Actions. Update CODEOWNERS
  paths, the PR template and required check names with the workflows. Check actual
  repository protections and environment rules. Preserve existing approval requirements.

## 3. Native and npm packaging

**GitHub.** Package one executable named `komnet` (`komnet.exe` on Windows) at each tar root. Emit
`komnet-v<version>-<suffix>.tar.gz` for the six rows above, one `SHA256SUMS` listing all six,
and matching `install.sh` and `install.ps1`. Bind the artifact manifest to the commit, toolchain, target,
version, digest and run. Validate the entire set before uploading. Keep release archives free
of Node, npm add-ons and compiler dependencies.

**Installer.** Preserve latest and pinned tag resolution, `--version`, `--install-dir`,
`--from-source`, `KOMNET_VERSION`, `KOMNET_INSTALL_DIR`, `KOMNET_FROM_SOURCE`, default
`~/.local/bin`, platform aliases, PATH guidance and the existing unsupported-platform diagnostic.
Verify the exact checksum before extracting. Test missing and corrupt files. Make source mode
build the selected Rust ref with locked Cargo dependencies and the existing HTTPS/SSH fallback.
Replace the verified executable atomically. Preserve old `KOMNET_LIB_DIR` contents and the
previous launcher for downgrade. Never edit shell startup files or require elevated privileges.

On both Windows CPUs, verify PE headers, imports, checksum rejection, replacement,
sign-in registration in an isolated profile, daemon restart, sealing and MCP over stdio.
Install the matching `win32` npm package with all five staged library tarballs. Check each local resolution.

**npm.** Keep `komnet`, `@komnet/protocol`, `@komnet/core`, `@komnet/daemon` and `@komnet/mcp`.
Keep the `packages/<name>` directories as distribution metadata and README locations where
useful, including the `packages/cli` path in `server.json`. Replace workspace dependencies with
exact versions at pack time. Generate the ESM exports and type declarations from the Rust API
description into temporary packaging directories only. Compare the packed public surface with
v2.0.0 using runtime consumers and compile-time fixtures. Include `run`, `VERSION`, callbacks,
class instances, error codes, promises, `createMcpServer` with a caller-provided backend,
`runStdioServer`, and the three executable names `komnet`, `komnetd` and `komnet-mcp`.

Use exact-version optional platform packages carrying the executable and Rust Node-API module.
Verify namespace publishing rights and platform selection early. Include glibc and musl Linux
where supported, both macOS CPUs, and inventory any further working npm host combinations
before restricting package metadata. Test unsupported CPUs and missing optional packages with
actionable diagnostics. No network download at runtime. Validate the entire dependency graph
in a disposable registry, including clean global install, local import, `npx`, signal and exit
propagation, and operation outside the checkout. No compiler should be required on a consumer host.

**MCP and plugins.** Preserve `mcpName` and `server.json` name `io.github.Komdosh/komnet`,
the npm package identifier, version, `npx` hint, `mcp` argument and stdio transport. Keep
`glama.json` and the context-independent `docker/introspection/Dockerfile`. Test the current
Alpine/musl path or use a compatible Git-equipped image. Test both a disposable initialized
network and a mounted configured home with a real initialize and tools/list exchange.
Marketplace installs can follow `main` ahead of a release. Keep version checks and a documented
pin to the old plugin tag until the matching binary is installed. Exercise both upgrade orders.

## 4. Versioning and publication

1. **Decide.** Port `scripts/release-version.mjs` to Rust with `--check`, `--apply`,
   `--verify` and `--notes` equivalents. Fetch complete history and tags. Preserve the JSON
   decision and existing non-merge commit classification. `feat`, `fix` and `perf` trigger
   patches. Breaking markers require an explicit version. Other subjects alone do nothing.
   Preserve release-commit loop prevention and serialized releases. Reject invalid, stale,
   existing or decreasing versions and unintended branches.
2. **Bump.** Use the Cargo workspace version as the single source. Reconcile all inherited
   crate versions, lockfile, CLI, MCP server, five package manifests, generated platform
   packages and exact dependency pins, both versioned Codex manifests and both registry fields.
   Verify the tag, installed binaries and MCP initialize result against that version. Require a
   hand-written Rust migration entry under `[Unreleased]` before the first release. Preserve
   existing notes fallback, dates, compare links, reference symmetry and idempotent reruns.
3. **Verify the bumped tree.** Prepare one local release commit from the intended main SHA.
   Pass that exact tree to all required matrix and packaging jobs, including the bumped
   lockfile. Allow only expected release edits. Confirm remote main is unchanged before pushing.
   A manual `dry_run` must stop with a decision, diff, test evidence, packaged artifacts and
   notes. It must leave main, tags, GitHub Releases, npm and the MCP Registry untouched.
4. **Tag.** For the real run, push the verified `chore(release)` commit and annotated tag
   together with a non-forced atomic push under existing repository controls. Call the reusable
   release workflow directly. Keep separate entry points for an existing tag and a human
   tag push. Resolve the peeled commit and verify its version again. Deduplicate concurrent
   attempts by tag. If an entry point lacks a verified build, rebuild and verify that tagged
   SHA with the same jobs. Never mix outputs from different builds of the same version.
5. **Publish GitHub assets.** Use a draft to check all nine files, notes and compare link.
   Verify downloads and extraction by tag before making the release public. Verify the public
   pinned installer and, for the newest stable release, both installers under `releases/latest/download/`.
   Perform an actual clean install, `doctor` on a configured fixture, a two-home exchange,
   daemon start/stop and a stdio handshake. Record the release URL and digests.
6. **Publish npm.** Restrict writes to the owning repository and `publishing` environment.
   Retain provenance and the configured npm authentication. Fail visibly when publishing
   credentials are unavailable on a real release. Publish platform packages first, then
   protocol → core → daemon → mcp → komnet. Stage packages under a non-default distribution
   tag, verify pinned installs with bounded propagation retries, then advance stable tags in
   dependency order. Verify unpinned global install, imports and `npx komnet mcp`.
   For a new name, npm can also create `latest` on first publication. Inspect tags
   directly. Existing libraries and the CLI keep their previous stable tags until
   the pinned installs and imports pass.
   When npm acknowledges a write but still reports a missing version, poll for
   visibility for up to 15 minutes per package and compare the registry SHA-512
   integrity with the original tarball.
   If processing outlasts the workflow window, wait for that comparison to succeed
   before retrying the failed publication job. A 404 during processing cannot
   establish that the write failed.
7. **Publish the MCP Registry entry last.** Require the exact npm version to be installable
   first. Use the pinned publisher and GitHub OIDC. Check the exact name and version before
   writing, poll until the entry is visible, and start the advertised command. Record all
   channel results together. A skipped channel leaves the release incomplete.

### npm publishing credentials

The 2.1.0 workflow uses the existing `publishing` environment and a direct
`npm publish --tag staging` with provenance. The tag controls version selection.
The separate [npm staging workflow](https://docs.npmjs.com/staged-publishing/)
requires maintainer approval. npm plans to
[retire direct publication with granular access tokens in January 2027](https://docs.npmjs.com/about-access-tokens/#direct-publishing-is-being-deprecated).
Before that change, arrange trusted publishing for every package with its owners
and verify the promotion permissions separately. Preserve the environment gates.

## 5. First release, recovery and subsequent versions

- Rehearse a manual **2.1.0** in a disposable repository or equivalent isolated Git fixture.
  Recalculate if a newer minor has shipped. In the new Auto Release workflow, block push-based
  releases while the latest stable tag predates the first Rust version recorded for cutover.
  Keep explicit manual dispatch available and test the hold against the complete branch history.
  Land the verified Rust-only tree, run the manual dry run on main, then dispatch the same
  explicit version for publication. Compare the candidate tree digest with the dry run.
  Keep main free of further release commits until all channels pass. Check that the first
  stable Rust tag restores automatic patch selection and that a failed publish blocks the
  next version until recovery finishes. Require a completed publication record for the
  preceding Rust tag, with digests and GitHub, npm and registry results, before the next bump.
- In the fixture, run a second cycle with a real `fix:` change to prove **2.1.1** selection,
  updated links and package pins, then exercise a docs-only no-op, breaking-change stop and
  explicit next minor. Do not manufacture a public patch just to test automation. Check the
  first genuine post-migration release against this evidence.
- **Before a public write**, stop on mismatch, fix the candidate and rerun. **After a partial
  publish**, pause promotion, save the tag, SHA, asset manifest, tarballs and completed steps.
  Retry only missing steps from the same verified artifacts. Verify existing digests or registry
  metadata before skipping. A conflict requires a new version. Never replace published bytes,
  move an existing tag or assume that registries can be rolled back together.
- **If users are affected**, stop the new daemon and its supervisor restart loop, pin the last
  verified version through the same installer or npm channel, restore the matching user unit,
  editor launchers and plugin revisions where changed, then restart one daemon per home.
  Compare pending/processed IDs, approvals, outstanding commits and seal status before and
  after sync. Preserve new messages and Git history. Do not restore an old clone over new work.
  Publish recovery instructions and a corrected forward release. Rollback of the local binary
  cannot retract published packages, registry entries or remote messages.
