# Komnet migration to Rust

**Migration plan, 2026-12-15.** Ship one native `komnet` executable covering the CLI, daemon,
MCP server and gateway helpers. Existing teams keep their Git repositories, local homes, editor
configurations, package names and workflows. A clean checkout must build, test and package the
native product without Node or TypeScript. Remove TypeScript from the release tree **before** the
first stable Rust tag.

Start with [the execution checklist](todo.md). Use the [compatibility inventory](parity.md) to
scope each change, [the 451 baseline cases](cases.csv) to record its tests and the
[release runbook](release.md) to rehearse and publish. See [progress](progress.md) for verified revisions and open gates.

## What we are replacing

The published baseline is [v2.0.0](https://github.com/Komdosh/komnet/releases/tag/v2.0.0)
(`87c5f0e`). The source reference is
[`9777e30`](https://github.com/Komdosh/komnet/tree/9777e30471413235f4e1c09dad0b36772ddedaf8).
Only the release runner and development dependencies changed between those revisions.
[CI](https://github.com/Komdosh/komnet/actions/runs/48487220583) passed 451 tests in 89 suites on
each Linux/macOS and Node 24/26 combination. [The successful release run](https://github.com/Komdosh/komnet/actions/runs/46004152363)
also built both CPU architectures on both operating systems and published to GitHub, npm and the MCP Registry.

| Surface      | Baseline to preserve                                                                                                          |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------- |
| Source       | 78 implementation files and 29 test files in five TypeScript packages, plus two build/release and four gateway `.mjs` scripts |
| CLI          | 39 command dispatch cases, help, 58 long options, the dedicated daemon and MCP entry points, exit codes 0 through 6           |
| Local API    | 58 IPC methods, including five excluded from direct dispatch, plus Markdown inbox files                                       |
| Editor API   | 18 MCP tools, three static resources, one resource template, four standalone setup targets, four marketplace plugins          |
| Distribution | Four native archives, installer, checksums, five public npm packages with imports, MCP Registry, Glama introspection image    |

Refresh this baseline for every intervening production fix. Keep the last working TypeScript
release available by immutable tag and checksum for mixed-version tests and rollback. Never
vendor that implementation into the Rust tree.

## Design decisions

Preserve the [North Star](../docs/design/00-north-star.md), [protocol v1](../spec/komnet-protocol-v1.md)
and [communication boundary](../docs/adr/0024-communication-only-product-boundary.md).
Record a successor to [ADR 0010](../docs/adr/0010-typescript-node-stack.md) and amend
[ADR 0011](../docs/adr/0011-self-contained-binary-distribution.md) before switching builds.
The distribution guarantee survives. Rust replaces the embedded Node runtime. Keep Git 2.42+
and the user's Git configuration, signing tools and credential handling. Preserve operation with a local bare remote.

ADR 0010 rejected Rust while the protocol was changing rapidly. The published v1 format,
real Git tests and recorded clients now give the port a compatibility target. The remaining
cost is maintaining native builds and npm bindings. Prove these before porting the full engine.

Use one Cargo workspace, one pinned stable toolchain, one checked-in lockfile and one workspace
version. The arrows below point to dependencies. Build a single executable from the CLI crate.

```text
komnet-cli ──→ komnet-mcp ──→ komnet-daemon ──→ komnet-core ──→ komnet-protocol
     └──────────────────────→ komnet-daemon
komnet-node ──→ public library APIs of all five crates
```

| Owner                                | Responsibility and implementation choice                                                                                                                                                                                                                   |
| ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/protocol`                    | Pure Rust values, identifiers, path rules, compatibility codecs, ordering and transition validation. Use explicit wire mappings and a tested YAML emitter. Keep unknown fields and distinguish omitted fields from nulls.                                  |
| `crates/core`                        | One `Network` facade over domain modules. Own Git subprocesses, file locks, local policy, SQLite, sync, inbox, tasks, reviews, claims and sealing. Use bundled SQLite with JSON support. Preserve process exit classification and cancellation.            |
| `crates/daemon`                      | Typed requests shared by socket and direct backends, per-network work scheduling, config reload, delivery, notifications, session lifetime and user services. Use Tokio for I/O and timers. Keep blocking database and filesystem work off the event loop. |
| `crates/mcp`                         | Rust stdio server with explicit schemas, tool dispatch, resources and session guide. Select the Rust transport against recorded client conversations. Keep schema and handler ownership here.                                                              |
| `crates/cli`                         | Rust library plus the `komnet` binary. Own argument parsing, output, interactive confirmation, setup, diagnostics, self-launch and filesystem gateway adapters. Preserve the existing direct-only operations.                                              |
| `crates/node`                        | Rust Node-API bindings for the five published import surfaces. Generate only loader, SDK interop, executable shims and declarations at pack time. Keep business behavior in the same Rust libraries.                                                       |
| `xtask`, `tests/compat`, `packaging` | Rust release tooling, independent process tests, cross-version fixtures and package templates. Keep build dependencies out of the shipped executable.                                                                                                      |

The native binary and its five Rust crates must have no Node dependency. Node remains necessary for npm
consumers, npm publication and compatibility tests. A CLI-only npm wrapper would strand existing
library consumers. A subprocess bridge would also change synchronous functions, class identity and
callbacks. Prove the hardest binding and MCP SDK cases early. If parity fails, delay cutover.

## Order of work

| Stage | Deliverable                                                             | Evidence required to advance                                                                                                    |
| ----- | ----------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| A     | Freeze contracts, create the workspace and prove difficult integrations | Reproducible reference, signed bytes, npm imports, MCP exchange and four native builds                                          |
| B     | Port protocol, identity, network initialization and rooms               | Two independent homes exchange readable metadata using real Git                                                                 |
| C     | Complete direct messaging and recovery                                  | Both directions of the two-client conversation, transport outage, exact inbox recovery and human relay                          |
| D     | Port coordination and retention                                         | Competing claims converge, guarded reviews and tasks survive sealing, a different client resumes an interrupted seal            |
| E     | Complete daemon, CLI, MCP, setup and gateways                           | Mixed client and daemon versions, real stdio, supervisor tests and relay round trips                                            |
| F     | Complete imports, installers and GitHub Actions                         | Candidate artifacts install through every channel and the release rehearsal has no publishing side effects                      |
| G     | Remove the old implementation and switch releases                       | No TypeScript in a clean tree, complete test mapping, verified upgrade and rollback, manual stable release and next-patch proof |

Build vertical slices in the candidate branch. For example, a send slice includes the wire
encoder, policy decision, Git write, direct call, CLI result and a second real recipient.
Start IPC, MCP, bindings and release tooling once their contracts exist. Keep one owner for
wire fixtures, SQLite, Git locks and the version writer. Integrate every slice against the same
reference. Keep production on the current toolchain until the candidate passes the dual checks.
Do not run two implementations as writers for the same home in a shadow comparison.

## Data continuity

| Data                      | Rule during upgrade and rollback                                                                                                                                                                                                                              |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Shared Git record         | Keep `main`, orphan `room/<id>` refs, files, signatures, leases and transactions in place. No backfill, history rewrite, new server or protocol bump. Preserve ancestry through compaction.                                                                   |
| Local Git repository      | Reopen existing bare object stores, tracking refs, worktrees and lock conventions. Unpushed room **and record** commits are the durable outbox. Never replace a clone to upgrade it.                                                                          |
| Local identity and policy | Keep the registry of homes, machine marker, config v1, network selection, subscriptions, project bindings, approval records and operator-edited policy. Preserve path precedence, comments in local policy, modes and atomic writes.                          |
| SQLite                    | Open schema `3` in place with the existing WAL, timeout, table and metadata conventions. Preserve cursors, `processed_at`, exact local views, queue diagnostics, room discovery, notification and retry state. Test the existing mismatch rebuild separately. |
| Integrations              | Preserve inbox Markdown, gateway queues and routing files, service labels, socket, logs and editor pins. Replace an owned launcher path only when required. Preserve unrelated user edits.                                                                    |

The cache can be reconstructed for delivery, but rebuilding it can re-deliver completed work
and lose local evidence. Treat a reset on a normal upgrade as a release failure. Exercise an
old home with unsent work, completed and pending IDs, stalled tasks, a live review, one local
approval and a suspended seal. Stop the old process, upgrade, resume, exchange messages, stop
again and downgrade. Compare the same state after each step. An online peer can stay on v2.0.0 throughout.

## Acceptance policy

1. **Every existing test gets a successor.** Preserve the stable IDs in [cases.csv](cases.csv).
   Fill `replacement` with executable test selectors and require evidence they ran. Build-specific
   cases may test the equivalent Rust guarantee. Reject unmapped, skipped, empty or vacuous cases.
2. **Compare observable behavior.** Use disposable homes, repos and keys. Capture exit code,
   stdout, stderr, JSON schemas, file bytes, Git trees and parent relationships, IPC frames,
   notifications and MCP transcripts. Normalize only recorded nondeterminism such as temporary
   paths, clocks and generated IDs with a consistent bijection. Compare canonical signing bytes
   exactly. Never normalize away missing fields, ordering, error codes or authorship.
3. **Run mixed versions.** Exercise old/old as the control, old/Rust and Rust/old in both roles,
   and Rust/Rust. Cross CLI and MCP clients with both daemons and repeat in direct mode.
   Fault-inject disconnects, lost push acknowledgments, process death and concurrent writers.
   Use separate homes except during a stopped-process upgrade or downgrade.
4. **Measure operation.** Record cold CLI latency, daemon idle CPU and memory, poll frequency,
   fetch counts, delivery latency, seal duration and archive size on identical fixtures and runners.
   Investigate regressions against repeated baseline runs. A quiet network must retain adaptive
   polling and avoid redundant fetches, commits and notifications.
5. **Ship the tested revision.** Require the [release checks](release.md) on the bumped tree.
   Preserve test fixtures and old binary interoperability jobs after the source removal.
   A successful compile, matching test count or green upload alone cannot close the migration.

The proposed first stable Rust version is **2.1.0** if compatibility holds and that version
remains available. Reserve the minor bump for manual dispatch. Continue automatic patch releases
afterward. A compatibility break blocks this plan until resolved or separately approved with a
major-version migration. This proposal authorizes no release or change to a user's local services.
