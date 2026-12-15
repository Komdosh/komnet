import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { Layout } from '@komnet/core';
import { DaemonClient, openBackend } from '@komnet/daemon';

assert.equal(process.platform, 'win32');
assert.equal(process.arch, process.env.ARCH);
for (const name of ['komnet', '@komnet/protocol', '@komnet/mcp']) {
  assert.ok(Object.keys(await import(name)).length);
}
const layout = new Layout(process.env.KOMNET_HOME);
assert.ok(await DaemonClient.isAlive(layout.socketPath));
const backend = await openBackend({ layout, session: true });
try {
  assert.equal(backend.mode, 'daemon');
  assert.equal((await backend.call('status', {}, 'sample')).agentId, 'test');
} finally {
  await backend.close();
}
const input = JSON.stringify({jsonrpc:'2.0', id:1, method:'initialize', params:{
  protocolVersion:'2025-11-25', capabilities:{}, clientInfo:{name:'probe', version:'1'}
}}) + '\n';
const output = execFileSync(process.execPath, ['node_modules/@komnet/mcp/dist/bin.js'], {
  input, encoding:'utf8', timeout:30000,
});
assert.equal(JSON.parse(output).result.serverInfo.name, 'komnet');
