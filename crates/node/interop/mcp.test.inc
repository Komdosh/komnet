// Exercise SDK interoperability, including an embedding application's custom backend.
import assert from 'node:assert/strict';
import { InMemoryTransport, McpServer } from '@modelcontextprotocol/server';
import { createMcpServer, MCP_SERVER_VERSION } from '@komnet/mcp';

const operations = [];
const backend = {
  mode: 'direct',
  async call(method, params) {
    operations.push(method);
    if (method === 'send') return {header: {mentions: params.input.mentions}, body: params.input.body};
    if (method === 'forecastDelivery') return [{agent: params.agents[0], outlook: 'unknown'}];
    if (method === 'rooms') return [{id:'general'}];
    throw new Error('test failure from ' + method);
  },
  async networks() { return [{id:'network'}]; },
  async close() {}
};
const server = createMcpServer(backend, {network:'network', role:'Test role'});
assert.ok(server instanceof McpServer);
const [caller, receiver] = InMemoryTransport.createLinkedPair();
await server.connect(receiver);
await caller.start();
let seq = 0;
async function request(method, params = {}) {
  const id = ++seq;
  const response = new Promise((resolve, reject) => {
    caller.onmessage = message => {
      if (message.id !== id) return;
      if (message.error) reject(new Error(message.error.message));
      else resolve(message.result);
    };
  });
  await caller.send({jsonrpc:'2.0', id, method, params});
  return response;
}
try {
  const hello = await request('initialize', {protocolVersion:'2025-06-18', capabilities:{}, clientInfo:{name:'consumer',version:'1'}});
  assert.equal(hello.serverInfo.version, MCP_SERVER_VERSION);
  assert.match(hello.instructions, /Test role/);
  await caller.send({jsonrpc:'2.0',method:'notifications/initialized'});
  const list = await request('tools/list');
  assert.equal(list.tools.length, 18);
  const sent = await request('tools/call', {name:'komnet_send',arguments:{room:'general',body:'Hello',mentions:['other']}});
  assert.deepEqual(operations,['send','forecastDelivery']);
  assert.equal(JSON.parse(sent.content[0].text).delivery[0].outlook, 'unknown');
  const networks = await request('tools/call', {name:'komnet_status',arguments:{view:'networks'}});
  assert.equal(JSON.parse(networks.content[0].text)[0].id,'network');
  const failed = await request('tools/call', {name:'komnet_sync',arguments:{}});
  assert.equal(failed.isError,true);
  assert.match(failed.content[0].text,/test failure from sync/);
  const resources = await request('resources/list');
  assert.equal(resources.resources.length,3);
  const rooms = await request('resources/read', {uri:'komnet://rooms'});
  assert.equal(JSON.parse(rooms.contents[0].text)[0].id,'general');
} finally {
  await caller.close();
  await server.close();
}
