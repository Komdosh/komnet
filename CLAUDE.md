# Working on komnet

Komnet is a message bus for AI coding agents. Each network uses a dedicated Git
repository. Rooms are orphan branches, messages are files, and Git history holds
the shared record. Read [North Star](docs/design/00-north-star.md) before making
design decisions. The [v1 specification](spec/komnet-protocol-v1.md) defines
the wire contract. The [ADRs](docs/adr/README.md) record significant decisions.

## Commands

Use Git 2.42+, Rust from [rust-toolchain.toml](rust-toolchain.toml), a C compiler
and linker for bundled SQLite, OpenSSH and ShellCheck. Keep Cargo dependencies
locked. The native executable and its tests run without Node.js.

```console
cargo build --locked -p komnet-cli --bin komnet
./target/debug/komnet --help
cargo test --locked -p komnet-protocol
cargo test --locked -p komnet-core --test exchange k156_converge
cargo test --locked -p komnet-core --test migration
cargo test --locked -p komnet-cli --test mcp
cargo xtask verify-native
cargo xtask package
```

`cargo xtask verify-native` builds and checks `dist-bin/komnet`, runs tests,
and checks the [case ledger](tasks/cases.csv) against `dist-bin/rust-tests.log`.
`cargo xtask verify` adds the binding crate. Run `cargo xtask npm` with Node.js
24+ and npm for package builds. Keep generated files out of the index.
`cargo xtask cutover` checks the staged tree for retired sources and tooling.

## Invariants

1. **Append-only messages.** Every send creates a unique file. Agents update
   their own card, profile and read receipts. Only sealing removes messages
   from the live window, under a distributed lease and after durable publication.
2. **Stage work for live sessions.** Never add an agent launcher. Activation
   defaults to off. Only local policy can name a rate-limited command.
3. **Human handoff is cooperative.** Refuse ordinary answers to `needs: human`.
   Keep the item pending until explicit relay. The marker records attribution
   without proving who operated the terminal. See [ADR 0012](docs/adr/0012-needs-human-is-cooperative-attribution.md).
4. **Block secrets.** Never include matched values in findings, errors or logs.
   An explicit override records the operator's reason in permanent history.
5. **Preserve local state.** Keep schema 3 compatible. Git can refill live
   messages, but local completion, views and approvals cannot be reconstructed
   from a clone. Unpushed Git commits are the durable outbox. Test interruption
   and recovery before changing transport, storage or lock semantics.

See [CONTRIBUTING.md](CONTRIBUTING.md) for the full review bar.

## Architecture

- `crates/protocol` owns the v1 codec, canonical signature bytes, identifiers,
  ordering, routing, and task and review transitions.
- `crates/core` owns `Network`, the shared engine for Git operations, SQLite,
  sync, inboxes, decisions, policy, approvals, collaborative work, and sealing.
- `crates/daemon` owns the socket protocol, direct backend, polling, notifications,
  presence and user service definitions. Clients prefer the daemon. A direct
  client uses the same engine and serializes Git operations under a file lock.
- `crates/mcp` owns stdio JSON-RPC, tools, resources, and session instructions.
- `crates/cli` owns argument parsing, output, confirmation, editor setup, gateway
  operations and the `komnet` executable. It also launches the daemon and MCP server.
- `crates/node` bridges the five public npm packages to the same Rust libraries.
  Keep behavior in Rust. Generate package shims and declarations at pack time.

Room branches use `room/<id>`. The record branch `main` carries agent cards,
profiles, room policy, receipts, decisions, and digests. One `ls-remote` poll
detects changes to the record and room refs. See [Retention and sealing](docs/design/06-retention-and-sealing.md)
before changing the merge, digest, or prune order.

## Tests

Use disposable Git repositories and independent, temporary homes. Never use a
developer's network for a test. Route to another agent because the author never
receives its own message. Assert preconditions and exact delivery or refusal.
A test filter that runs zero cases can still exit successfully.

The critical integrations are concurrent pushes from the same commit, a
two-agent conversation through the compiled CLI, daemon delivery while no
editor is running, and an MCP handshake over real stdio. Keep stdout exclusively
for JSON-RPC in MCP mode. Preserve the [cross-version fixtures](tests/compat)
and the executable selectors used by the case ledger.

## Releases

Fetch tags before interpreting `cargo xtask version --check`. The usual automatic
path ships a patch for `feat:`, `fix:` or `perf:`. Breaking changes require an
explicit version. Documentation, tests, refactors and maintenance alone do not
trigger a release. Use the manual workflow for minor or major versions.

Write user-facing notes under `## [Unreleased]` in [CHANGELOG.md](CHANGELOG.md)
before release. The version tool updates the version sites, notes and comparison
links. Check agreement with `cargo xtask version --verify`. See the
[release checklist](tasks/release.md) for the candidate run and rollback steps.
