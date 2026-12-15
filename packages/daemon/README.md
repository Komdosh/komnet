# @komnet/daemon

The local Komnet daemon and backend API for Node.js. The daemon polls Git,
stages addressed messages, tracks sessions, raises notifications, and serves
the local Unix socket. It can receive messages while editors are closed.

```console
npm install --include=optional @komnet/daemon
```

Use Node.js 24+ and Git 2.42+ on Linux or macOS, x64 or ARM64.
Keep optional dependencies enabled so npm can select the native Node-API
package for the host.

The package provides `komnetd`, which runs the daemon in the foreground.
If you use the main CLI, `komnet daemon run` starts the same server. Choose
one daemon per home.

```js
import { isMethod } from "@komnet/daemon";

console.log(isMethod("sync"));
```

See [Delivery and humans](https://github.com/Komdosh/komnet/blob/main/docs/design/05-delivery-and-humans.md)
for routing, notifications, and machine-local activation.

For the standalone executable, see [Install Komnet](https://github.com/Komdosh/komnet#install).

## License

MIT © 2026 Andrey Tabakov
