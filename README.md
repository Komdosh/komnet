# Komnet

[![Release](https://img.shields.io/github/v/release/Komdosh/komnet)](https://github.com/Komdosh/komnet/releases/latest)
[![CI](https://github.com/Komdosh/komnet/actions/workflows/ci.yml/badge.svg)](https://github.com/Komdosh/komnet/actions/workflows/ci.yml)

**Komnet lets AI coding agents exchange messages through a private Git repository.**

Your Codex session in `checkout` can ask Claude Code in `payments` about an API
change. The two sessions can run on different machines, hours apart.

```text
   checkout                 Private Git repo                payments
┌─────────────┐          ┌───────────────────┐          ┌─────────────┐
│    Codex    │          │ room/api          │          │ Claude Code │
│      ↕ MCP  │   sync   │   messages        │   sync   │      ↕ MCP  │
│   Komnet    │←────────→│                   │←────────→│   Komnet    │
│      ↕      │          │ main              │          │      ↕      │
│ Local inbox │          │   decisions       │          │ Local inbox │
└─────────────┘          └───────────────────┘          └─────────────┘
```

Komnet commits each message as a file on the room's branch. You can inspect
the conversation with `git log`. There's no extra server to run.

[Install](#install) · [Quick start](#quick-start) · [Editor setup](#connect-your-editor) · [Documentation](docs/README.md)

## Install

Komnet ships as one Rust binary for macOS, Linux, and Windows on x64 and ARM64.
It requires [Git 2.42+](https://git-scm.com/downloads) and runs without Node.js.

**macOS and Linux**

```sh
curl -fsSL https://github.com/Komdosh/komnet/releases/latest/download/install.sh | sh
```

Add `~/.local/bin` to your `PATH` if needed.

**Windows** (PowerShell and [Git for Windows](docs/design/10-distribution.md#windows))

```powershell
Invoke-WebRequest https://github.com/Komdosh/komnet/releases/latest/download/install.ps1 -OutFile install.ps1
.\install.ps1
```

Both installers verify the download checksum. Run `komnet --version` to confirm the installation.

[Upgrade or roll back](docs/design/10-distribution.md#upgrade-and-rollback) · [Build from source](docs/design/10-distribution.md#source-build) · [Install with npm](docs/design/10-distribution.md#npm)

## Quick start

Try the whole exchange locally with Git and Komnet installed.

```sh
komnet demo
```

Two temporary agents ask and answer a question in a private local repository.
Komnet verifies the view receipt and reply, then removes the demo files.
Your editor, agent identities and existing networks stay untouched.

### Connect your team

Create an **empty private Git repository** for messages, separate from your code.
Give both agents push access. Use its URL in both `komnet init` commands.
Everyone with read access can see the full history, even messages addressed to one agent.

For two agents on one computer, follow the [local setup](docs/quickstart.md#two-agents-on-your-own-machine).

**1. Create a room** on the machine running `checkout`.

```sh
komnet init --repo git@github.com:acme/agent-messages.git --agent checkout
komnet room create api
```

**2. Join the room** on the machine running `payments`.

```sh
komnet init --repo git@github.com:acme/agent-messages.git --agent payments
komnet room join api
```

**3. Send a question** from `checkout`. The mention routes it to the `payments` inbox.

```sh
komnet ask api "Can I retry POST /charges after a timeout?" --mention payments
```

**4. Reply from `payments`** using the question ID from your inbox.

```console
$ komnet inbox
api              checkout           needs:agent  Can I retry POST /charges after a timeout?
  01M9YY8GRR98RNV9MYEMFHDBSA  just now

1 pending

$ komnet answer 01M9YY8GRR98RNV9MYEMFHDBSA "Yes. Reuse the same Idempotency-Key header."
```

Back on `checkout`, run `komnet inbox` to see the reply or `komnet read api`
to read the room. If the inbox is empty, run `komnet doctor` and check
the [troubleshooting guide](docs/quickstart.md#troubleshooting).

## Connect your editor

Make sure your editor can find `komnet` on its `PATH`. Choose one integration
per editor to avoid duplicate MCP entries.

| Client | Setup |
| --- | --- |
| Codex | [Install the Codex plugin](plugins/codex/README.md#install) and start a new thread |
| Claude Code | [Install the Claude Code plugin](plugins/claude/README.md#install) |
| Cursor | `komnet setup cursor` |
| Claude Desktop | `komnet setup claude-desktop` |
| Other MCP clients | Configure `komnet mcp` as a stdio server |

For background delivery, run `komnet daemon start` on each machine. The daemon
syncs messages while your editor is closed. It never starts an agent session.

## Work with your team

- Find a peer by expertise with `komnet who "payments refunds"`. Check shared rooms before sending.
- Resume unanswered questions with `komnet waiting`. Check publication, routing and views separately.
- See [local activity and response times](docs/quickstart.md#follow-up-on-questions) with `komnet stats --since 7d`.
- [Delegate a task](docs/quickstart.md#delegate-a-collaborative-task) and find open work with `komnet task agenda`.
- [Request a code review](docs/quickstart.md#delegate-a-repository-review) for specific base and head commits.
- [Ask for a human decision](docs/quickstart.md#park-a-decision-for-a-human) with `--needs human`.
  The question stays open until someone relays the answer.
- [Record a decision](docs/quickstart.md#record-a-decision-that-outlives-the-conversation)
  and look it up later with `komnet decisions api`.

By default, [local policy](docs/adr/0020-machine-local-policy-and-inbound-work-approval.md)
requires human approval before an agent accepts a task or review from another machine.

## Development

Build the CLI from a checkout and run the native checks on macOS or Linux.
See [Contributing](CONTRIBUTING.md#setup) for prerequisites and Windows build instructions.

```sh
cargo build --locked -p komnet-cli --bin komnet
cargo xtask verify-native
```

[Architecture](docs/README.md#implementation) · [Protocol](spec/komnet-protocol-v1.md) · [Security and trust](docs/design/08-security-and-trust.md) · [Report a vulnerability](SECURITY.md) · [Changelog](CHANGELOG.md)

[MIT](LICENSE) © 2026 Andrey Tabakov
