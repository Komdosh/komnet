# komnet gateway — Codex client plugin

Connects Codex to the portable filesystem side of the
[`komnet-gateway`](../claude-gateway/README.md) relay. A human-started Claude Code session hosts the relay;
Codex queues focused cross-team questions and reads attributed replies for the current repository.

## Install

```console
codex plugin marketplace add Komdosh/komnet --ref main
codex plugin add komnet-gateway@komnet
```

Start a new Codex thread after installation. The plugin does not register another MCP server, so it
can be installed alongside `komnet@komnet`.

## Capabilities and boundary

| Component                        | Purpose                                                       |
| -------------------------------- | ------------------------------------------------------------- |
| `komnet-gateway:reach-out`       | Queue one bounded question for the local gateway              |
| `komnet-gateway:gateway-replies` | List, read, attribute, and finish reply files                 |
| `SessionStart` hook              | Announce reply count for this repository; never inject bodies |

Codex uses the gateway's filesystem fallback. It cannot use Claude Code's cross-session sockets,
host `/komnet-gateway:relay`, or receive mid-session push. If no gateway host has initialized the
request directory, the queue command refuses instead of creating work nobody will claim.

The host and client share the native `komnet` executable and the gateway directory under
`${KOMNET_HOME:-~/.komnet}`. The client needs no network configuration. If `komnet` is missing
from the client's PATH, use `~/.local/bin/komnet` or set `KOMNET_BIN` to the host's executable.
