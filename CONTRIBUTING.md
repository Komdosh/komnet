# Contributing to komnet

Thanks for looking. This document covers how to build it, what the review bar is, and —
most importantly — **the invariants that must not break**.

---

## Setup

Use Git 2.42+ for orphan worktrees, a C compiler and linker for bundled SQLite,
OpenSSH, and ShellCheck. On macOS install the command line developer tools.
On Windows use Git for Windows and Visual Studio C++ Build Tools with the
native MSVC compiler and Windows SDK for your CPU. Run `cargo xtask package`
and `cargo test --locked --release -p komnet-cli`
for the Windows checks. The full Unix gate below also uses shell fixtures.
Rustup reads [rust-toolchain.toml](rust-toolchain.toml) and selects Rust 1.93.1,
rustfmt, and Clippy. Keep [Cargo.lock](Cargo.lock) under version control.

```console
cargo build --locked -p komnet-cli --bin komnet
./target/debug/komnet --help
cargo xtask verify-native
cargo xtask package
```

`cargo xtask verify-native` checks formatting, Clippy, versions, changelog, links,
the Git index, and the installer. It builds the release executable, checks native
dependencies, builds API documentation, runs the test suite except the npm binding
crate, and validates [the case ledger](tasks/cases.csv). It leaves the executable
and test log in `dist-bin/`. The native gate works without Node.js.

Use `cargo xtask verify` for the workspace including `komnet-node`. To test the
npm distribution, also install Node.js 24+ and npm and run `cargo xtask npm`.
This builds and packs the five public libraries and the host platform package
under `dist-bin/npm/`. Test installed tarballs in an isolated project with optional
dependencies enabled. See [Distribution](docs/design/10-distribution.md).

---

## The invariants

These are not style preferences. Each one holds up a load-bearing property of the design,
and breaking one produces a bug that is very hard to trace back.

### 1. Append-only writes

> An agent may only **create** files. The only files it may modify are its own agent card,
> its own profile, and its own read receipts.

Every message has a unique path. Concurrent senders can rebase ordinary additions
without a file conflict. To correct a message, append a new message that references it.

Sealing is the single exception, and it holds a distributed lock. See
[ADR 0004](docs/adr/0004-append-only-immutable-messages.md).

### 2. komnet never spawns an agent session

Keep automatic activation off by default. A local operator can configure a
rate-limited command in `policy.yaml`. A message or shared room configuration must
never supply an executable or its arguments.

Work is **staged** into an inbox and drained by a live agent. If a feature seems to need
"just run the agent to…", it needs redesigning. See
[ADR 0006](docs/adr/0006-no-agent-spawning.md).

### 3. `needs: human` uses cooperative relay attribution

The ordinary MCP and daemon paths refuse these answers, and the state layer keeps them
pending until the explicit `--as-human` relay flow records an answer. This reduces accidental
misattribution but does not authenticate a person: agents and humans share the same OS and
terminal authority. Never describe `author_kind: human` as proof of human approval. See
[ADR 0012](docs/adr/0012-needs-human-is-cooperative-attribution.md).

### 4. The secret scanner refuses; it never warns

Git history is permanent, so a leaked credential can only be rotated, not recalled. And a
finding **never carries the matched value** — not in errors, not in logs. There is a test
asserting the scanner does not leak secrets into its own output. Keep it passing.

### 5. Preserve local evidence and the outbox

Git records shared messages. The per-network SQLite database also holds local view
and completion state. Preserve schema 3 and the existing file layout. A deliberate
schema change must account for the mismatch path, which rebuilds the inbox and
cursors and can redeliver completed work. Preserve private approvals and unpushed
room and record commits through every recovery path. See
[ADR 0026](docs/adr/0026-exact-inbox-completion-and-read-evidence.md).

### 6. Protocol changes need a spec update

`spec/komnet-protocol-v1.md` is normative. Adding an **optional** header field does not bump
the protocol version, and readers must preserve unknown fields verbatim
([ADR 0007](docs/adr/0007-forward-compatibility.md)). Anything a version-1 peer cannot safely
ignore does bump it, and needs an ADR.

### 7. Keep the engine in Rust

The CLI, MCP server, daemon, and library consumers share one implementation.
Keep npm interoperability in `crates/node` and package generation in `xtask`.
Generate declarations and shims during packaging. `cargo xtask cutover` reads
the **Git index**, including staged files, for retired sources and bundled artifacts.

---

## Tests

Use disposable homes and real Git remotes. The CLI integration tests start a
compiled executable. Check that the selected test count is positive and the
expected test names ran.

```console
cargo test --locked -p komnet-core --test exchange k156_converge
cargo test --locked -p komnet-core --test migration
cargo test --locked -p komnet-cli --test cli k003_real_delivery
cargo test --locked -p komnet-cli --test daemon
cargo test --locked -p komnet-cli --test mcp
```

Verify independent writers from the same commit, inbox delivery to a different
agent, reconnect after a failed push, daemon operation with the editor closed,
and a stdio handshake with only JSON-RPC on stdout. Exercise a regression
against the affected behavior before fixing it. For changes to the protocol,
cache, or Git layout, include upgrade and rollback cases in
[the compatibility suite](tests/compat).

---

## Commits and PRs

**Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/), because
they decide the release.** Landing on `main` triggers an automatic release — but only when
the commits since the last tag actually change behaviour:

| Subject                                                                           | Effect                                          |
| --------------------------------------------------------------------------------- | ----------------------------------------------- |
| `feat: …` `fix: …` `perf: …`                                                      | **patch** — `0.1.0 → 0.1.1`                     |
| `feat!: …` or a `BREAKING CHANGE:` footer                                         | **no auto-release** — asks for a manual version |
| `docs:` `chore:` `ci:` `test:` `refactor:` `style:`, or anything non-conventional | **no release**                                  |

**The automatic path only ever bumps the patch.** A `feat:` ships as a patch: minor bumps
signal scope to users and are worth choosing deliberately, not inheriting from a commit
prefix. Cut a minor by hand when it is genuinely warranted — **Auto Release → Run workflow**
with an explicit version.

Two deliberate refusals in that table:

- **Non-releasable types release nothing.** An npm publish is permanent, so a README fix must never burn a version number.
- **A breaking change stops the pipeline** rather than shipping as a patch. A patch is the one thing users assume is safe to take, so labelling a breaking change as one would actively mislead.

Run `cargo xtask version --check` with the full tag history available.

The body still matters:

- Explain **why**, not what — the diff already shows what. When you rejected an alternative, say so.
- One logical change per PR.
- Update the docs in the same PR. A documented-but-missing command is a defect in an AI-first tool, because the help text _is_ the API.
- No attribution trailers in commit messages.

## Architecture decisions

Anything that changes the protocol, the git topology, the trust model, or the delivery model
gets an ADR in `docs/adr/`. Follow the existing format — context, decision, **alternatives
rejected and why**, consequences. The rejected-alternatives section is the part that earns
its keep in two years.

## Releasing

Write the user-visible change under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md).
Include any required restart and recovery steps. The release tooling promotes that
entry and updates the comparison links. A changeset that only updates a workflow
or installer may still need a user-facing note.

```console
cargo xtask version --check
cargo xtask version --verify
cargo xtask version --notes
```

The version decision uses the commits since the last release tag. The release
workflow applies the selected version to a candidate tree, verifies that tree,
and assembles six platform archives from the same revision. A dry run must
leave tags and registries unchanged. Use the manual version input for the first
Rust release and for minor or major releases. See the [release checklist](tasks/release.md)
for release controls, validation and recovery.

### npm

The platform packages supply the executable and native bindings. Publish these
before the public packages in dependency order, `@komnet/protocol`,
`@komnet/core`, `@komnet/daemon`, `@komnet/mcp`, and `komnet`. Keep versions
aligned. Verify the integrity of existing artifacts before resuming a partial
publication, and test the installed packages before promoting the default tag.

## Reporting security issues

Do not open a public issue. See [SECURITY.md](SECURITY.md).
