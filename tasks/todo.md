# Rust migration checklist

[Plan](plan.md) · [Compatibility inventory](parity.md) · [Case ledger](cases.csv) · [Release runbook](release.md)

Start at A1. Within each group work in order unless a prerequisite is listed separately.
Each box names the owner or path and the result to demonstrate. Submit one small change at a
time. Split repeated work by module, command, package or platform. Use the same ID in test
evidence. Each checkpoint requires all preceding boxes in its group, the applicable native
checks and the existing TypeScript checks while that tree remains.

## A. Freeze the reference and test the risky choices

- [ ] **A1** Pin the source SHA, released binaries, npm tarball integrity and Git versions in
      `tests/compat`. Reproduce the baseline suite. Compare actual case names with `cases.csv`.
      Record the last supported OS, libc and CPU combinations for each channel.
- [ ] **A2** In `docs/adr`, record Rust ownership, npm compatibility, protocol continuity
      and the switch from SEA. Resolve the [documented discrepancies](parity.md#reconcile-discrepancies-before-cutover)
      with examples and tests. Preserve decision history.
- [ ] **A3** Create Cargo workspace, locked dependencies, pinned toolchain and CLI skeleton.
      Verify `--version`, help, failure exit and native builds on all four runners.
- [ ] **A4** Build the Rust process harness in `tests/compat` with ephemeral Git remotes, two
      homes, isolated Git config, deterministic clocks, pseudo-terminal and a raw MCP client.
      Record baseline CLI, IPC, stdio and disk fixtures. A deliberate changed result must fail.
- [ ] **A5** Prototype protocol serialization. Cross-sign and verify both directions using
      throwaway SSH keys. Cover quoted scalars, YAML folding, Unicode, extra keys, empty values,
      timestamps and trailing newlines. Require byte-for-byte canonical form.
- [ ] **A6** Prototype `crates/node` and `crates/mcp`. Import a synchronous codec, await a
      callback-driven call and connect a client to the SDK-compatible server. Smoke-test a
      packed native module on Node 24/26. Check platform package naming and publishing access.
- [ ] **A7** Add read-only Cargo and parity jobs alongside the existing CI matrix. Prove a
      failed legacy check, failed Rust check and missing platform each block the candidate.

**Checkpoint A.** A reference run is reproducible and the signed-message, native-package
and MCP risks have passing examples. Stop the switch if any example depends on ported TypeScript.

## B. Open the same networks from Rust

- [ ] **B1** Port protocol IDs, path builders, refs, permissions and errors. Reject invalid
      identifiers before filesystem access. Check monotonic ULIDs, ordering and unsupported versions.
- [ ] **B2** Complete message parsing, creation and serialization with all optional and
      extension fields. Validate legacy files and malformed input. Test deep and orphan replies.
- [ ] **B3** Port core layout, atomic saves, config and network selection. Reopen default and
      provisioned homes. Test explicit home, agent, project binding and network precedence.
- [ ] **B4** Port the Git runner. Test PATH fallback and override, timeouts, graceful then
      forced termination, author settings, concise errors and failure classification.
- [ ] **B5** Port file locking and Git hygiene. Exercise contention across old and new processes,
      fresh and stale locks, pre-boot PID reuse, failed commits and staged debris isolation.
- [ ] **B6** Implement `init` and repository operations. Initialize empty and adopt populated
      transports, test local bare and non-bare remotes, reopen the shared object store and
      read existing manifests without replacing them.
- [ ] **B7** Implement cards, profile, agent provisioning and machine registry. Verify add,
      list, path, rename, collision reporting, tool pinning, propagation to new homes, default
      profile, sensitive input rejection and advisory role updates.
- [ ] **B8** Implement room create/list/show/join/leave and machine room. Check orphan topology,
      subscriptions on cards, worktree lifetime, existing policy and retention defaults.
- [ ] **B9** Implement project bindings and network list/use. Verify nested paths, unbinding,
      role conflicts, multiple identities and config reload. Confirm product directories are unchanged.

**Checkpoint B.** One old client and one Rust client can join the same network, discover each
other, switch projects and reopen each other's metadata. Only owned files change.

## C. Deliver a complete direct-mode conversation

- [ ] **C1** Implement the SQLite cache and direct backend. Test schema 3 with WAL, concurrent
      readers, metadata and local completion state. Rebuild an incompatible test cache and
      check documented re-delivery without losing approvals or unpushed work.
- [ ] **C2** Port scanner, manifest and authenticity checks. Test blocking and sanitized failures,
      the explicit recorded override, none/git/signed modes, missing signing key, mismatched
      author and delivery with a warning on verification failure.
- [ ] **C3** Wire send, ask and decide through core and the real CLI. Check body and reference
      encoding, parent and seen links, machine mention expansion, forecast and policy refusal.
      Race two pushes based on one commit and verify both files survive rebase retry.
- [ ] **C4** Port sync detection and routing. Poll main and rooms once, refresh changed metadata
      before verification, fetch changed subscriptions and report new rooms, threads, malformed
      files, edits and deletions. Exercise self, direct, room, machine and human fallback routing.
- [ ] **C5** Port outboxes and interrupted-write repair. Lose connectivity before push, restart,
      reconnect and drain room and main commits in order exactly once. Distinguish queued from
      rejected. Recover interrupted worktrees without discarding legitimate local commits.
- [ ] **C6** Implement Markdown staging and inbox inspection. Assert exact paths, priority order,
      filter-before-limit, preview, processed view and idle silence. Preserve pending items on
      inspection. Report unknown state during a failed check.
- [ ] **C7** Wire answer, complete and reopen by ID. Test two sessions handling different items,
      a later arrival, repeated operations, restart and refusal of bulk drain. Confirm the
      parent completes only on a successful reply or explicit completion.
- [ ] **C8** Implement human relay with the interactive CLI and existing confirmation callback.
      Test cancellation, absence of a terminal, ordinary-path refusals and attribution on a
      confirmed reply. Exercise reply limits, per-thread reset and explicit human requests.
- [ ] **C9** Port receipts, trace and mentions. Merge simultaneous filtered views, preserve
      exact `read_ids`, separate legacy watermarks from exact views and detect direct replies.
      Discover mentions outside subscriptions without changing membership.
- [ ] **C10** Port live reads, search, history and decisions. Compare thread order, scope,
      `--since`, limits, supersession, sealed sources and refusal in unfollowed rooms.
- [ ] **C11** Port handshake and bounded waits. Verify targeted greeting, acknowledgement,
      invalid acknowledgement rejection, matching thread and health-aware timeout.
- [ ] **C12** Port watch and status across networks. Check metadata-only streams, backlog
      versus arrivals, once, filters, deduplication, quiet versus degraded timeouts, session
      context and changes to surrounding rooms.

**Checkpoint C.** Execute init → join → ask → sync → inspect → answer → trace with both
implementations as sender. Repeat through an outage and a stopped-process upgrade and downgrade.
Compare the Git log, exact inbox rows, published receipts and CLI status codes.

## D. Coordinate work and compact history

- [ ] **D1** Implement policy search, policy initialization, approvals and revocation.
      Test never/remote/always, explicit local peers, missing or invalid policy and isolated
      per-network grants. Preserve comments and verify approvals stay local.
- [ ] **D2** Port resource claim events and reduction. Check TTL bounds, renewal, competing
      holders, contender visibility, expiry, release and exit 5.
- [ ] **D3** Port task creation, offers and claims. Cover free, agent and machine targets,
      policy refusal followed by approval, simultaneous claims, losing evidence and convergence.
- [ ] **D4** Implement all task actions, guarded authority, retargeting, refinement, release,
      blocked/stuck human escalation, completion, cancellation and reopening. Test invalid
      event retention, stale health and the active-thread reply-budget exemption.
- [ ] **D5** Port task detail, agenda, resume and attention. Check ordered evidence, selected
      unclaimed work, ownership, cross-room counts, brief ordering and body-free interruption reasons.
- [ ] **D6** Port review requests and updates. Validate canonical repositories, immutable
      revisions, relative scope, references, deadlines, approval, role transitions, discussion
      limits and terminal states. Verify no product repository access.
- [ ] **D7** Port seal eligibility, chronological boundaries and protected sets.
      Check age, count, interval, unresolved needs, active task/review chains, decisions,
      monthly batches and repeatable dry checks.
- [ ] **D8** Port the version 2 remote lease and version 1 transaction. Race acquisition, expire
      a lease, verify ownership before each destructive step and resume a pinned boundary after
      a crash. Never remove a successor's lock.
- [ ] **D9** Implement merge, deterministic digests and decision numbering, room pruning and
      cursor repair. Interrupt at each durable boundary, lose a push acknowledgment and resume
      from the opposite implementation. Check reachability and absence of duplicate records.
- [ ] **D10** Connect manual seal and automatic scheduling. Verify interleaved sends during
      fetch, per-step locking, rollback of unpublished seal work, retry backoff and manual retry.

**Checkpoint D.** Reconstruct the same histories and winners on two machines. Force a crash
during compaction, then prove a peer can recover without losing any accepted event.

## E. Run continuously and integrate with editors

IPC work can start after C1. Complete operation coverage after D. Port each group of methods
as its core feature lands. Keep one shared typed request model.

- [ ] **E1** Implement the IPC codec, socket, client and error envelopes. Test fragmented and
      combined frames, oversized input, stale socket recovery, identity mismatch, cancellation,
      one daemon per home and shutdown during a call.
- [ ] **E2** Wire the direct and daemon dispatch tables. Exercise all 58 methods, five
      direct-mode exclusions, forced direct mode, offline fallback, per-call network overrides,
      config changes, stale daemon guidance and no duplicate mutation after disconnect.
- [ ] **E3** Port sync loops and wakeups per network. Test hot/warm/cool/idle/paused, jitter,
      failure backoff, suspend/resume, new config and background delivery with no agent or
      explicit sync. Assert no repeated fetch on unchanged refs.
- [ ] **E4** Implement presence and session lifetime. Test overlapping sessions, throttling,
      activity evidence, clock skew, live/stale/away transitions, MCP attachment, advisory
      profile publication failures and no arrival commits for ordinary one-shot commands.
- [ ] **E5** Port OS, file, terminal, webhook and silent notification modes. Test sanitization,
      fallback, stalled-task deduplication and suppression of ordinary mention alerts while a
      session is active. Human requests and blocking items must still interrupt.
      Use a local test endpoint for the webhook.
- [ ] **E6** Preserve operator-configured activation with inert executables in isolated tests.
      Verify default off, local-only argv, no shell or message input, per-network rate limit,
      presence suppression and failure logging.
- [ ] **E7** Implement daemon run/start/stop/status/install/uninstall, signals, logs and
      supervisor integration. Check self-launch from a single binary, `dev.komnet.daemon` on
      launchd and user `komnet.service` on systemd. Test service upgrades in isolated OS accounts.
- [ ] **E8** Complete CLI formatting and diagnostics. Verify every [command and flag](parity.md#command-and-integration-contract),
      identity refusal, stable JSON, color, broken pipes, transport repair hints, stale locks,
      unknown commands and doctor against a real broken and recovered fixture.
- [ ] **E9** Implement MCP lifecycle, instructions and resources. Use a raw client over stdio
      against the packaged executable. Check initialization, desktop project context, all four
      resource forms, budget, clean EOF, signal handling and JSON-RPC-only stdout.
- [ ] **E10** Implement all [tool modes](parity.md#mcp-stdio) in small groups. Compare actual
      schemas, result payloads, validation errors and authority restrictions. Repeat the shared
      inbox case across simultaneous MCP and CLI sessions, restart and both backend modes.
- [ ] **E11** Port standalone setup and removal for Claude Code, Claude Desktop, Cursor and
      Codex. Apply twice and uninstall twice. Preserve unrelated JSON/TOML, hooks, identity pins,
      custom config roots and pre-existing service state.
- [ ] **E12** Replace Claude gateway `watch-inbox.mjs` and `await-reply.mjs` with Rust helper
      commands. Test routes, thread-before-room selection, atomic request claiming, watcher
      plus polling fallback, bounded deduplication, degradation/recovery notices, reply counts,
      timeout exit 3, `KOMNET_NETWORK` and `KOMNET_RELAY_POLL_MS`.
- [ ] **E13** Replace Codex gateway `queue-request.mjs` and `replies.mjs`. Preserve the
      project-directory `cksum` key, request JSON names, atomic rename, missing-host refusal,
      file validation, list/read and pending-to-delivered moves. Support unconfigured clients
      using the host-installed binary, with a discoverable path outside the client's PATH.
- [ ] **E14** Update gateway preflight, both marketplaces, four plugin trees, hooks, README
      files, skills, commands, agent descriptions and MCP declarations. Test local install,
      direct and relay modes, startup silence, metadata-only gateway notices and a queued
      question and reply across old/new plugins. Keep the relay human-started.

**Checkpoint E.** Run each CLI and MCP client against each daemon version and in direct mode.
Confirm background delivery without an active session. Check user-service lifecycle on both
platforms. Validate all plugin paths and examples without opening a paid agent session.

## F. Replace the build and publishing pipeline

Follow the [release runbook](release.md). Start version tooling after A, bindings alongside
each module and installer work once the CLI can self-launch.

- [ ] **F1** Implement `xtask` native checks, package staging, target detection and the four
      archive builds. Inspect dependencies. Run the installed binary with no Node on PATH.
- [ ] **F2** Port version decision, apply, verification and notes. Run K083–K106 against the
      new implementation, with synthetic tagged histories, malformed inputs and drift at every site.
- [ ] **F3** Complete Node-API exports one package at a time in dependency order. Compare
      runtime and generated declaration consumers against all five baseline `index` files.
      Include in-process CLI, daemon and SDK use, type errors and callback lifetimes.
- [ ] **F4** Stage platform packages and npm manifests. Install in a disposable registry.
      Verify all three executables, local imports, global install, clean npx invocation,
      correct platform selection and absent optional dependencies.
- [ ] **F5** Replace both installer branches. Test latest and pinned archives, source clone
      fallback, checksum rejection, custom destination, missing Git, unsupported CPU, failed
      upgrade with intact previous command and a clean downgrade.
- [ ] **F6** Update the registry manifest and introspection image. Test the exact advertised
      command and build the image from both documented contexts. Probe a configured home and
      a disposable network.
- [ ] **F7** Update `ci.yml`, dependency automation, ownership and check requirements.
      Compare native and legacy evidence. Verify candidate jobs have no publication side effects.
- [ ] **F8** Replace `autorelease.yml` internals. Rehearse manual minor, automated patch,
      no-op, breaking stop, duplicate-tag rejection, concurrent main movement and dry run.
      Verify the actual bumped tree including its lockfile.
- [ ] **F9** Replace `release.yml` internals. Exercise reusable, manual and tag routes,
      all target smoke tests, archive validation, GitHub draft, npm staging and registry
      readback against fixtures. Simulate partial failure and resume without double publication.

**Checkpoint F.** Every baseline case has a passing successor and all additional contract
tests pass. An isolated release rehearsal produces installable binaries, package tarballs and
metadata from a single SHA. Record the results and measured differences.

## G. Delete TypeScript and cut over

- [ ] **G1** Refresh the reference against main and the latest release. Reconcile intervening
      bug fixes and case IDs. Close the dual-run comparison with zero unexplained differences.
      Preserve old releases, standalone fixtures and the case ledger.
- [ ] **G2** In the candidate tree, remove all five package `src` and `test` TypeScript trees,
      package tsconfigs, root `tsconfig*.json`, root workspace `package.json`, `pnpm-lock.yaml`,
      `pnpm-workspace.yaml`, `.node-version` and obsolete Prettier configuration. Keep only the
      npm distribution metadata required by F4.
- [ ] **G3** Remove the two obsolete build/release scripts, four gateway modules and all live
      invocations. Remove tsc, tsbuild references, SEA, esbuild, postject, oxlint and legacy
      dev dependencies. Update ignore rules for Cargo and generated package outputs.
- [ ] **G4** Enforce a tracked-file gate for zero `.ts`, `.tsx`, `.mts`, `.cts`, declarations,
      TS configs and vendored or compiled legacy implementation. Scan active paths for stale
      script names, old launchers, pnpm and Node-only native jobs. Permit historical evidence
      and isolated npm compatibility tooling. Test the guard with a planted fixture.
- [ ] **G5** Update README, CONTRIBUTING, CLAUDE, SECURITY, documentation map, quickstart,
      design pages, ADR index, package READMEs and examples. Replace stale commands, verify
      links and supported platforms, preserve historical records and write the upgrade,
      rollback and restart notes under `[Unreleased]`.
- [ ] **G6** In a new clone with empty build caches run the Rust-only native gate, full
      compatibility suite, mixed-version matrix, npm consumers, plugin tests and release dry
      run. Rehearse the same-home downgrade before changing the default branch.
- [ ] **G7** Land the tested cutover under the release hold. Check main, manual version and
      release diff. Use GitHub Actions for the first stable release, then record tagged SHA,
      run URLs, checksums, installs, package versions and registry readback.
- [ ] **G8** Restore normal auto-release. Verify the next-patch rehearsal using the shipped
      workflow revision. Keep a mixed-version canary, deletion guard, post-install smokes and
      changelog/version checks in routine CI.

**Complete when** a fresh checkout contains zero TypeScript sources, all replacement tests
run, old and new clients interoperate, upgrades preserve user state, and the published Rust
release installs through every supported channel with subsequent release automation verified.
