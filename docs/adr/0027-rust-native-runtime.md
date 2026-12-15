# 0027. Use a single native Rust runtime

## Context

ADR 0010 chose TypeScript while v1 was evolving. The published v2.0.0 clients,
protocol fixtures and real Git histories now supply an independent compatibility
target. The executable must work in editors and services with no Node installation.
The five published npm modules have library users as well as command-line users.

## Decision

Use one locked Cargo workspace. Protocol owns wire bytes and transitions. Core owns
the transport and local state. Daemon, MCP and CLI clients call the same engine.
Rust Node-API bindings preserve synchronous operations, callbacks, objects and
promises. Package generation may emit loaders, SDK glue, shims and declarations.
The executable never depends on those bindings. The production switch depends on
compatibility tests, including signature bytes, stopped-home rollback, native
platform builds, npm import tests and a dry run of the bumped release tree.

Keep protocol v1, the existing branch topology, local paths and SQLite schema 3.
A home can contain unpushed commits and exact local completion evidence. Reuse
its object store and database in place. Keep operator activation off by default
and accept only local, rate-limited argv under ADR 0006.

The v2.0.0 implementation sets a default room budget of 12. It declines the send
that would meet the parking threshold, before a file is created. For a budget of
three, two consecutive agent messages make the next ordinary agent send fail.
Review discussion counts only discussion events. An active task is exempt.
Explicit human attribution resets the count. Older rooms keep their own budgets.

## Alternatives rejected

Embedding Node in a native launcher retains two runtimes and the old engine.
A subprocess API changes synchronous imports and callback lifetime. Rebuilding
local homes discards the durable outbox and can redeliver completed work.
Converting a refused review message into an escalation would add a new public
event that the sender never chose to write.

## Consequences

The release must validate native archives and platform-specific Node-API packages
on each supported system. The previous tag remains available for rollback.
This supersedes ADR 0010 for the native candidate. The TypeScript reference
remains the production baseline until all migration gates pass.
