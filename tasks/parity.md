# Compatibility inventory

[Plan](plan.md) · [Work items](todo.md) · [Release runbook](release.md) · [Test cases](cases.csv)

This is the minimum for the first Rust release. File names refer to the
[reference tree](https://github.com/Komdosh/komnet/tree/9777e30471413235f4e1c09dad0b36772ddedaf8). Recheck new functionality on main before deleting the old tree.

## Regression tests

| Package                 | Cases | Stable IDs |
| ----------------------- | ----: | ---------- |
| CLI and release tooling |   112 | K001–K112  |
| Core                    |   249 | K113–K361  |
| Daemon                  |    26 | K362–K387  |
| MCP                     |    26 | K388–K413  |
| Protocol                |    38 | K414–K451  |

Each CSV row records the test, original path and declaration line at the pinned revision.
The `work_item` column assigns its primary [checklist item](todo.md). Filter by that ID when
porting a slice. Cross-cutting cases may turn green only after dependent slices land.
Both executions of the parameterized shared-inbox test have their own ID. Keep the names as
historical evidence. Put the Cargo package and full test name in `replacement`, one selector
per line within a quoted cell if several are needed. Match selectors against actual test events.
A single test may cover several cases only if it asserts each outcome. Append new IDs for later
production changes. Add tests for all the boundaries below even where v2.0.0 had no coverage.

## Source ownership

Paths below omit `packages/<package>/src/` and the `.ts` extension. Each row names a Rust
owner and the behavior to exercise. Every package's `index` also feeds the npm export comparison.

| Package  | Modules                                                                 | Required behavior                                                                                                                                                                                  |
| -------- | ----------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| protocol | `errors identifiers ids paths version`                                  | ULIDs including time and overflow boundaries, reserved names, slugging, case and path safety, refs, write permissions, unsupported versions and error types                                        |
| protocol | `message ordering`                                                      | Markdown and YAML round trips, seven kinds including system messages, defaults, unknown fields, tags and references, machine tokens, canonical bytes, deep threads, missing parents and clock skew |
| protocol | `claim review task`                                                     | Wire keys, value constraints, transition and author rules, optional fields, rejection of malformed events                                                                                          |
| core     | `layout config fs net errors network`                                   | Home selection, atomic persistence, manifest, initialization, shared orchestration, subscriptions, health, diagnostics and error codes                                                             |
| core     | `git/runner git/repo git/hygiene lock`                                  | Git discovery, subprocess timeouts, staging boundaries, retry and repair, live holder detection and worktree safety                                                                                |
| core     | `agent/card agent/profile network/agents`                               | Registration, machine grouping and collisions, subscriptions, environment descriptions, profile validation, session reconciliation, live/away derivation                                           |
| core     | `room/config room/store network/rooms`                                  | Orphan branches, join/leave, safe message paths, creation defaults, persisted retention and reply policy                                                                                           |
| core     | `authenticity network/authenticity scanner/secrets`                     | Manifest selection, sender checks, SSH signatures, scanner refusal and redaction, allowed override evidence                                                                                        |
| core     | `sync/cadence sync/detector sync/routing network/outbox`                | Adaptive polling, changed heads, unreadable content and anomalies, routing, ordered local backlog and retry                                                                                        |
| core     | `state network/inbox network/waiting`                                   | Schema 3, priority and filters, exact completion, previews, bounded waits and restart                                                                                                              |
| core     | `agent/receipt network/delivery network/discovery network/reading`      | Exact views and legacy progress, delivery trace, unfollowed mentions, search, history and superseded decisions                                                                                     |
| core     | `policy approvals network/approvals`                                    | Policy lookup and origin, activation constraints, local approvals, revocation and durable storage                                                                                                  |
| core     | `attention task/agenda task/tasks network/tasks`                        | Task ownership and health, event history, conflicts, agenda, resume and interruption reasons                                                                                                       |
| core     | `room/claims network/claims review/tasks network/reviews room/pressure` | Advisory leases, immutable review coordinates, lifecycle reduction and reply limits                                                                                                                |
| core     | `seal/digest seal/sealer seal/unresolved network/sealing`               | Eligibility, token ownership, transaction resumption, retention, records, pruning, cursor repair and retry                                                                                         |
| daemon   | `backend client protocol`                                               | Local config precedence, per-call network, identity checks, connection lifecycle and IPC compatibility                                                                                             |
| daemon   | `bin daemon loop notify supervisor`                                     | Process entry, continuous delivery, sessions, notifications, activation, shutdown and OS registration                                                                                              |
| mcp      | `bin run server`                                                        | Standalone entry, stdio transport, schemas, guide, tools and resources                                                                                                                             |
| cli      | `bin main output`                                                       | Commands, flags, identity assertions, terminal interaction, JSON, streams and process status                                                                                                       |
| cli      | `daemon-cmd diagnostics setup`                                          | Process control, failure explanations, doctor, editor configuration and removal                                                                                                                    |
| all five | `index`                                                                 | Runtime value exports, types, constants, constructors, callbacks, errors, SDK interoperability and package entry points                                                                            |

## Command and integration contract

Use [CLI dispatch](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/packages/cli/src/main.ts#L3880) and the built process as references.
Test each command's default form, subcommands, valid and invalid options, JSON and human
output, stdout versus stderr, closed pipes, help and no-argument usage.

| Area                | Commands and subcommands                                                                                                                      |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| Setup               | `init`, `setup`, `uninstall`, `doctor`, `agent add/list/path`                                                                                 |
| Routing             | `network list/use`, `project bind/current/list/unbind`, `room list/create/join/leave/show`                                                    |
| People and machines | `agents`, `profile show/update`, `presence`, `machine [set/room]`, `machines`, `peers`                                                        |
| Messages            | `send`, `ask`, `answer`, `decide`, `decisions`, `read`, `history`, `search`, `handshake [ack]`                                                |
| Delivery            | `inbox [complete/reopen]`, `trace`, `receipts`, `mentions`, `watch`, `sync`, `status`                                                         |
| Coordination        | `task create/claim/update/list/show/agenda/approve`, `review request/update/list/approve`, `claim [release]`, `claims`, `policy`, `approvals` |
| Operations          | `seal`, `daemon status/start/stop/install/uninstall/run`, `mcp`, `help`, `-h`, `-v`                                                           |

Long options, including the refused legacy drain and the repeatable values, must round-trip
through the parser with existing defaults, validation and precedence.

```text
--repo --network --agent --tool --needs --mention --machine --tag --priority --kind
--reply-to --force-unsafe --as-human --limit --thread --since --room --reviewer --base
--head --scope --ref --reply-budget --deadline --target --stale-after --free --mine --ttl
--init --revoke --title --purpose --peer --role --mission --focus --workspace --capability
--responsibility --constraint --help-with --interval --wait --once --new-only --all
--all-networks --live --away --drain --processed --check --direct --json --brief --version --help
```

Preserve success (0), runtime failure (1), usage (2), healthy watch timeout (3), inability
to check or approval required (4), unsuccessful claim (5) and identity refusal (6).
Check `KOMNET_HOME`, `KOMNET_AGENT`, `KOMNET_MACHINE_ID`, `KOMNET_GIT`, `KOMNET_SESSION`,
`CODEX_HOME`, working directory, Git identity, terminal detection and `NO_COLOR`.
Test CLI through the self-contained binary and the installed npm shims.

## IPC v1

The [method registry](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/packages/daemon/src/protocol.ts) defines newline-delimited
JSON on `daemon.sock` with mode 0600. Preserve request ID, optional network and params,
result/error envelopes, size limits including Unicode boundaries, fragmented frames, concurrent
requests, stale sockets, timeouts and unknown-method guidance. Compare every method's request,
result and error against both backends where applicable.

```text
status sync rooms roomShow roomCreate roomJoin roomLeave send answer
reviewRequest reviewUpdate reviews taskCreate taskClaim taskUpdate tasks
claim claimRelease claims taskShow agenda resume policy approvals approve approveRevoke
read history search decisions inbox health outbox surroundings trace forecastDelivery
inboxDrain inboxComplete inboxReopen agents machines peers machineRoom profileGet
profileUpdate presence announce handshake receipts mentions waitInbox seal sealCheck
```

The five exceptions to direct `call` are `ping`, `shutdown`, `sessionOpen`, `sessionClose` and
`networks`. Keep `Backend.networks()` available from local config. `inboxDrain` remains a
refusal with guidance. Never replay a mutation on socket loss when its outcome is unknown.

## MCP stdio

Capture the [registrations](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/packages/mcp/src/server.ts), negotiated protocol,
instructions, per-project role, tool schemas, constraints, annotations, error content and resource
MIME types. Enforce the existing 18-tool cap, 3,000-character instructions limit and 24,000
combined character budget with the same serialized length measurement as the client test.

| Tools                                                            | Modes to exercise                                                                               |
| ---------------------------------------------------------------- | ----------------------------------------------------------------------------------------------- |
| `komnet_inbox`, `komnet_inbox_item`                              | Pending, processed, owed, unrouted, filters, exact complete/reopen and refusal of drain         |
| `komnet_rooms`, `komnet_read`, `komnet_search`                   | Room list and machine room, messages, history, decisions, live search                           |
| `komnet_agents`, `komnet_status`                                 | Roster, presence, machines, peers, profile, describe self, status, networks, policy             |
| `komnet_trace`, `komnet_sync`, `komnet_wait`, `komnet_handshake` | Single message, room receipts, explicit poll, timeout with health, greeting and acknowledgement |
| `komnet_claim`, `komnet_review`, `komnet_task`                   | Acquire/release/list, request/update/list, create/claim/update/show/list                        |
| `komnet_send`, `komnet_ask`, `komnet_answer`, `komnet_decide`    | Delivery outlook, routing, threads, guarded replies and durable outcomes                        |

Read `komnet://inbox`, `komnet://rooms`, `komnet://profile` and the `komnet://room/{id}` template.
Keep confirmations, local approval grants and unsafe overrides off the tool surface. Check
actual support for per-call network choice on each tool. Preserve JSON-RPC-only stdout.

## Reconcile discrepancies before cutover

- [The README](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/README.md#L439) mentions six replies and [spec §4.4](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/spec/komnet-protocol-v1.md#L269)
  describes converting an over-budget review message. [Room defaults](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/packages/core/src/room/config.ts#L26)
  set 12. [The send path](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/packages/core/src/network.ts#L953) and
  [tests](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/packages/core/test/pressure.test.ts#L91) implement a local refusal.
  Preserve refusal, per-room settings, review discussion counting, the active-task exemption
  and reset by human attribution. Reconcile the normative text with an ADR and a mixed-client test.
- The [activation amendment](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/docs/adr/0006-no-agent-spawning.md#L73) and
  [daemon](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/packages/daemon/src/daemon.ts) allow a bounded local command.
  Preserve default-off behavior and operator-only configuration. Use inert test helpers.
  A remote message can never choose the command. Add no agent launcher.
- The [Claude manifest](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/plugins/claude/.claude-plugin/plugin.json) still says 31 tools.
  Verify all plugin descriptions against the 18 actual registrations. Remove stale references to
  managing product checkouts and avoid reintroducing retired bulk inbox actions.
- The [release writer](https://github.com/Komdosh/komnet/blob/9777e30471413235f4e1c09dad0b36772ddedaf8/scripts/release-version.mjs#L21) lists ten paths with eleven
  version values. Both fields of `server.json` matter. Treat copied counts and old release
  instructions as historical and verify the actual released files.
