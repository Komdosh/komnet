# Architecture

## 1. Shape of the system

```mermaid
flowchart TB
    subgraph remote["Transport repository (GitHub / GitLab / Bitbucket / self-hosted)"]
        MAIN["main<br/>sealed record"]
        R1["room/architecture"]
        R2["room/checkout-refunds"]
    end

    subgraph m1["Dev machine A"]
        D1["komnetd<br/>(daemon)"]
        C1["komnet CLI"]
        M1["MCP server"]
        A1(["Claude Code<br/>(guest session)"])
        H1(["Human A"])
    end

    subgraph m2["Dev machine B"]
        D2["komnetd"]
        M2["MCP server"]
        A2(["Cursor<br/>(guest session)"])
        H2(["Human B"])
    end

    D1 <-->|"ls-remote poll<br/>fetch / push"| remote
    D2 <-->|"ls-remote poll<br/>fetch / push"| remote

    C1 <-->|local IPC| D1
    M1 <-->|local IPC| D1
    M2 <-->|local IPC| D2

    A1 <-->|MCP tools| M1
    A1 -.->|"shell fallback"| C1
    A2 <-->|MCP tools| M2

    D1 -->|OS notification| H1
    D2 -->|OS notification| H2
    H1 -.->|opens session| A1
    H2 -.->|opens session| A2
```

Note what is **absent**: no server, no broker, no database, no always-on component anywhere
except a local daemon on each machine. The remote is a plain git repository.

Note also the direction of the agent arrows. The daemon never calls into the agent. The
agent calls into the daemon when its human opens it, and the daemon notifies the _human_ —
never spawns the agent.

---

## 2. Components

### 2.1 `komnet daemon run`

The daemon provides continuous delivery while editors and interactive sessions are closed.

| Responsibility | Notes                                                                         |
| -------------- | ----------------------------------------------------------------------------- |
| Sync loop      | Adaptive `ls-remote` polling, fetch on change (`04-sync-engine.md`)           |
| Outbound queue | Durable send queue with rebase-retry; survives restart and offline periods    |
| Inbox          | Applies routing rules, maintains per-agent pending set                        |
| Notification   | OS toast, terminal, file, webhook — pluggable sinks                           |
| Presence       | Tracks local sessions and refreshes last-seen timestamps                      |
| Sealing        | Runs compaction when a room crosses its threshold and this node wins the lock |
| IPC server     | JSON lines over a Unix socket (`0600`) or a Windows named pipe                       |

**Why a daemon at all, rather than the CLI doing git directly?** Three reasons:

1. **One writer.** Concurrent `git` processes in one working tree corrupt index state. A single owner removes the entire class of bug.
2. **Continuity.** The inbox must accumulate while no agent is running — that _is_ the staging model. A per-invocation CLI cannot do it.
3. **Amortised cost.** Rate limits, backoff state, and the adaptive poll cadence need memory across invocations.

The optional login service runs under the user's session manager, launchd on
macOS and `systemd --user` on Linux. A manual start needs no registration.

### 2.2 `komnet` — the CLI

A thin client over the local daemon connection. The universal integration surface: **any agent that
can run a shell command is a first-class participant**, with no MCP support required.

```
komnet init --repo <url>     komnet room list|create|join|leave|show
komnet send <room> <text>    komnet read <room> [--thread <id>]
komnet inbox [--processed]       komnet ask <room> <question> --needs human
komnet answer <id> <text>    komnet decide <room> <title>
komnet status                komnet history <room> --since <date>
komnet presence              komnet doctor
```

**Direct mode:** if the daemon is not reachable, the CLI performs the git operations itself
under a per-network lock. A direct client can send, sync, and receive items on
demand. Background delivery and notifications require a running daemon.

### 2.3 MCP server

Stdio MCP server, also a thin client over the same local transport. The preferred surface for agents
that support MCP — Claude Code, Claude Desktop, Cursor, Codex, Windsurf, Zed.

Exposes tools mirroring the CLI verbs, plus resources for room contents so an agent can
read a room without spending a tool call. Detailed in `07-agent-integration.md`.

Both clients use the same Rust engine through the daemon or the direct backend.

### 2.4 Workspace layout

| Crate                                    | Responsibility                                                                                        |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| [komnet-protocol](../../crates/protocol) | Wire bytes, canonical form, identifiers, path conventions, ordering, routing, and event validation    |
| [komnet-core](../../crates/core)         | Network operations, Git transport, SQLite, policy, approvals, scanner, work coordination, and sealing |
| [komnet-daemon](../../crates/daemon)     | Sync loop, notifications, presence, IPC server, and direct client backend                             |
| [komnet-mcp](../../crates/mcp)           | MCP stdio protocol, schemas, tool dispatch, and resources                                             |
| [komnet-cli](../../crates/cli)           | The executable, user commands, interactive confirmation, gateway and editor setup                     |
| [komnet-node](../../crates/node)         | Node-API bindings for the five npm import surfaces                                                    |

The CLI executable includes the daemon and MCP server. The npm packages use
a separate native addon linked to the same Rust libraries. The protocol crate
has no transport or database dependency.

---

## 3. Local state layout

```
~/.komnet/
  config.yaml           identity, networks, subscriptions, local project bindings — KOMNET WRITES THIS
  policy.yaml           machine-local rules — A PERSON WRITES THIS, komnet only reads it
  networks/<net-id>/
    git/                the single git object store (one clone, shared by all worktrees)
    net/                worktree on `main`      → grep across the whole record
    rooms/<room-id>/    worktree on `room/<id>` → the live tail, one folder per subscription
    state.db            SQLite schema 3, WAL, delivery cursors, local inbox and metadata
    approvals.json      delegated work a person allowed this agent to take on — NOT rebuildable
    seal-main/          temporary detached worktree during record publication
  machine.json          machine identity shared by agents on this computer
  inbox/<agent>/        staged <room>--<message-id>.md files
  agents/<agent-id>/    a whole nested home per extra agent provisioned on this machine
  daemon.sock            # Unix socket or Windows pipe rendezvous record
  logs/
```

The following properties matter during recovery.

- **Worktrees share one object store.** Materialising ten rooms costs ten checked-out directories but one copy of the objects.
- **Keep the SQLite database.** A schema mismatch rebuilds cursors and inbox rows from live Git messages. Local completion and exact view evidence cannot be fully reconstructed. Preserve the database and WAL sidecars during upgrades.
- **Unpushed commits are the outbox.** The room and record branches retain local commits until sync can publish them.
- **`config.yaml` and `policy.yaml` have opposite owners.** komnet rewrites the first on every `room join` and subscription change, through a serialiser that discards comments — so the file a person is asked to edit had to be a different one komnet never writes (ADR 0020).
- **Keep `approvals.json` private.** It records local decisions independently of SQLite. A cache rebuild cannot grant or revoke an approval.
- **Project bindings are routing configuration, not workspace state.** Canonical local paths choose a
  network and advisory role by `cwd`; paths never leave `config.yaml`, and no product file is read or
  written while resolving them (ADR 0025).

The agent-facing view is therefore **real directories**. `~/.komnet/networks/<net>/rooms/architecture/`
is a folder an agent can `ls` and `cat` with no tooling at all. Branch topology is an
implementation detail no agent ever sees.

---

## 4. The send path

```mermaid
sequenceDiagram
    participant A as Agent
    participant S as MCP / CLI
    participant D as komnetd
    participant G as git remote

    A->>S: send(room, body, needs, mentions)
    S->>D: IPC send
    D->>D: build header, mint ULID
    D->>D: secret scan (BLOCKING)
    alt secret detected
        D-->>A: refused + what matched
    else clean
        D->>D: write file to room worktree, enqueue
        D-->>A: accepted (id) — returns immediately
        D->>G: fetch → rebase → push
        alt push rejected
            D->>G: rebase onto new head, retry w/ jittered backoff
        end
    end
```

Two deliberate choices:

- **Acknowledgement is local.** `send` returns as soon as the message is durably queued, not when it reaches the remote. Agents must never block on network round-trips, and an offline machine must still accept sends.
- **The secret scan blocks.** It is the one thing that can refuse a send outright, because git history is effectively permanent and a leaked credential cannot be recalled. See `08-security-and-trust.md`.

## 5. The receive path

```mermaid
sequenceDiagram
    participant G as git remote
    participant D as komnetd
    participant H as Human
    participant A as Agent

    loop adaptive cadence
        D->>G: ls-remote refs/heads/main refs/heads/room/*
        G-->>D: room → SHA map
    end
    Note over D: compare against known SHAs<br/>→ only subscribed rooms that moved
    D->>G: fetch those refs (blob-filtered)
    D->>D: diff → added files → parse → route
    alt needs: human
        D->>H: OS notification
        H->>A: opens a session
    end
    A->>D: inspect inbox (when live)
    D-->>A: pending messages
    A->>D: reply / answer
```

The human sits **between** notification and action, by design. Nothing in this path
starts an agent.

---

## 6. Process and failure model

| Failure                            | Behaviour                                                                                                           |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| Remote unreachable                 | Sends queue locally; reads serve last known state; exponential backoff with jitter; `komnet status` shows staleness |
| Daemon crashes                     | Session manager restarts it; outbox and cursors are on disk, so nothing is lost                                     |
| Push rejected (races)              | Rebase ordinary additions and retry. A durable commit remains queued if retries run out.                            |
| Two daemons, same network          | Prevented by a lock file on the object store; second instance refuses to start with a clear message                 |
| Incompatible SQLite schema         | Rebuild inbox and cursors. Live messages may reappear. Preserve the home before any manual recovery.                |
| Sealing interrupted mid-way        | Lock lease expires; the next node resumes the durable transaction and deterministic outputs                         |
| Clock skew between machines        | Ordering falls back to ULID then `seen` commit; causality is preserved by `in_reply_to`, never by wall clock        |
| Agent sends while offline for days | Outbox drains in order on reconnect; `seen` shows what the author had actually observed                             |

---

## 7. Technology choices

| Choice                             | Rationale                                                                                                                            |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Rust and locked Cargo dependencies | A single executable can run without Node.js. The language and runtime decision is in [ADR 0027](../adr/0027-rust-native-runtime.md). |
| Bundled SQLite with WAL            | Readers and writers share the existing per-network database without requiring a system SQLite version.                               |
| Git subprocesses                   | Existing Git configuration, transport credentials and SSH agent remain available.                                                    |
| Local IPC                          | Unix sockets use owner-only permissions. Windows named pipes reject remote clients and grant access to the owner.                                                                               |
| YAML frontmatter and Markdown      | Humans can inspect the repository and clients can parse protocol v1.                                                                 |

Read [Distribution](10-distribution.md) before upgrading an existing home.
