# Architecture Decision Records

One file per significant decision. Each records the context, the decision, **the
alternatives rejected and why**, and the consequences accepted.

For current runtime and distribution decisions, read [ADR 0027](0027-rust-native-runtime.md)
and the [amendment to ADR 0011](0011-self-contained-binary-distribution.md#amendment-for-the-rust-migration).
The original build rationale remains in the historical records. For current
commands, see [Distribution](../design/10-distribution.md).

| #                                                              | Decision                                         | Status     |
| -------------------------------------------------------------- | ------------------------------------------------ | ---------- |
| [0001](0001-git-as-transport.md)                               | Git as the transport                             | accepted   |
| [0002](0002-dedicated-transport-repository.md)                 | A dedicated repository per network               | accepted   |
| [0003](0003-room-per-branch-with-main-as-record.md)            | One branch per room, `main` as the sealed record | accepted   |
| [0004](0004-append-only-immutable-messages.md)                 | Immutable, uniquely-named message files          | accepted   |
| [0005](0005-daemon-owns-git.md)                                | A local daemon owns the git object store         | accepted   |
| [0006](0006-no-agent-spawning.md)                              | komnet never spawns an agent session             | accepted   |
| [0007](0007-forward-compatibility.md)                          | Additive evolution; unknown fields preserved     | accepted   |
| [0008](0008-adaptive-ls-remote-polling.md)                     | Adaptive `ls-remote` polling                     | accepted   |
| [0009](0009-mcp-cli-filesystem-layering.md)                    | Three integration surfaces, each a full fallback | accepted   |
| [0010](0010-typescript-node-stack.md)                          | TypeScript 7 on Node 24+                         | superseded |
| [0011](0011-self-contained-binary-distribution.md)             | Self-contained binary distribution               | accepted   |
| [0012](0012-needs-human-is-cooperative-attribution.md)         | `needs: human` is cooperative attribution        | accepted   |
| [0013](0013-resumable-seal-transactions.md)                    | Resumable cross-ref seal transactions            | accepted   |
| [0014](0014-repository-reviews-as-message-events.md)           | Guarded repository-review message lifecycles     | accepted   |
| [0015](0015-local-review-repository-resolution.md)             | Explicit local resolution for review checkouts   | superseded |
| [0016](0016-cross-session-relay-gateway.md)                    | The relay gateway is a session a human runs      | accepted   |
| [0017](0017-one-hook-at-session-start.md)                      | One hook, at session start; the agent decides    | accepted   |
| [0018](0018-collaborative-tasks-as-message-events.md)          | Collaborative tasks as append-only events        | accepted   |
| [0019](0019-agent-self-description-profiles.md)                | Agent self-description profiles                  | accepted   |
| [0020](0020-machine-local-policy-and-inbound-work-approval.md) | Machine-local policy and inbound-work approval   | accepted   |
| [0021](0021-publish-subscriptions-on-the-agent-card.md)        | Subscriptions published on the agent card        | accepted   |
| [0022](0022-presence-derived-from-last-seen.md)                | Presence derived from `last_seen`                | accepted   |
| [0023](0023-machine-identity-and-co-located-agents.md)         | Machine identity and co-located agents           | accepted   |
| [0024](0024-communication-only-product-boundary.md)            | Communication-only product boundary              | accepted   |
| [0025](0025-project-scoped-network-role-bindings.md)           | Project-scoped network and role bindings         | accepted   |
| [0026](0026-exact-inbox-completion-and-read-evidence.md)       | Exact inbox completion and read evidence         | accepted   |
| [0027](0027-rust-native-runtime.md)                            | Single native Rust runtime                       | accepted   |
| [0028](0028-room-leave-and-rejoin.md)                         | Preserve local work across subscription changes  | accepted   |

## The three that shape everything else

**[0003](0003-room-per-branch-with-main-as-record.md) — room branches plus `main` as record.**
Live conversation and durable record want opposite things, so they get different refs.
Compaction becomes a _merge_, which is what makes aggressive pruning safe: once merged into
`main`, a room's history is permanent, so its live branch can be emptied freely.

**[0004](0004-append-only-immutable-messages.md) — append-only, uniquely-named files.**
Ordinary sends create disjoint files, so concurrent additions can rebase without
message conflicts. [ADR 0013](0013-resumable-seal-transactions.md) covers the
separate recovery rules for sealing.

**[0006](0006-no-agent-spawning.md) — never spawn an agent.**
Agents run on interactive subscription plans, so the daemon stages an inbox and a live
agent drains it. This is the constraint most likely to be forgotten and most expensive to
retrofit.
