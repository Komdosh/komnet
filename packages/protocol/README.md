# @komnet/protocol

The Rust protocol v1 codec for Node.js. Parse and serialize messages, compute
canonical signature bytes, validate identifiers, derive paths, order threads,
and apply the task and review transition rules.

```console
npm install --include=optional @komnet/protocol
```

Use Node.js 24+ on Linux or macOS, x64 or ARM64.
Keep optional dependencies enabled so npm can select the native Node-API
package for the host.

```js
import { parseMessage, serializeMessage } from "@komnet/protocol";

export function readAndWrite(document) {
  const message = parseMessage(document);
  return serializeMessage(message);
}
```

See the [protocol specification](https://github.com/Komdosh/komnet/blob/main/spec/komnet-protocol-v1.md)
for the wire contract.

For the standalone executable, see [Install Komnet](https://github.com/Komdosh/komnet#install).

## License

MIT © 2026 Andrey Tabakov
