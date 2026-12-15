# @komnet/core

The Komnet engine for Node.js. It handles transport repositories, room
worktrees, local SQLite state, routing, policy, approvals, and sealing.
Transport operations use your Git installation.

```console
npm install --include=optional @komnet/core
```

Use Node.js 24+ and Git 2.42+ on Linux or macOS, x64 or ARM64.
Keep optional dependencies enabled so npm can select the native Node-API
package for the host.

```js
import { Layout } from "@komnet/core";

export function inboxDatabase(home, network) {
  return new Layout(home).statePath(network);
}
```

Keep each agent's home intact when switching versions. It holds local Git
commits, approvals, and inbox state. Use [the upgrade instructions](https://github.com/Komdosh/komnet/blob/main/docs/design/10-distribution.md#upgrade-and-rollback)
to stop writers and preserve pending work.

For the standalone executable, see [Install Komnet](https://github.com/Komdosh/komnet#install).

## License

MIT © 2026 Andrey Tabakov
