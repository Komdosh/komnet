// Exercise SDK interoperability, including an embedding application's custom backend.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { InMemoryTransport, McpServer } from '@modelcontextprotocol/server';
import { createMcpServer, MCP_SERVER_VERSION } from '@komnet/mcp';
import { run } from 'komnet';

const operations = [];
const backend = {
  mode: 'direct',
  async call(method, params) {
    operations.push(method);
    if (method === 'send') return {header: {id:'01M9YY8GRR98RNV9MYEMFHDBSA', room:params.room, mentions:params.input.mentions}, body: params.input.body};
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
  assert.deepEqual(operations,['send','trace','forecastDelivery']);
  const receipt = JSON.parse(sent.content[0].text);
  assert.equal(receipt.publication, 'unknown');
  assert.equal(receipt.delivery[0].outlook, 'unknown');
  assert.deepEqual(receipt.forecast, receipt.delivery);
  assert.equal(receipt.trace, 'komnet trace ' + receipt.message.header.id);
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

// Node can put its stdio pipes into nonblocking mode. Keep the same session
// open between requests and split the second frame inside a UTF-8 character.
const root = mkdtempSync('/tmp/kn-');
try {
  Object.assign(process.env, {
    HOME:root, KOMNET_HOME:join(root,'home'), GIT_CONFIG_GLOBAL:'/dev/null',
    GIT_CONFIG_NOSYSTEM:'1', GIT_ALLOW_PROTOCOL:'file', GIT_TERMINAL_PROMPT:'0',
    GIT_AUTHOR_EMAIL:'agent@komnet.invalid', GIT_COMMITTER_EMAIL:'agent@komnet.invalid',
    GIT_AUTHOR_NAME:'Komnet test', GIT_COMMITTER_NAME:'Komnet test',
  });
  delete process.env.KOMNET_AGENT;
  for (const network of ['alpha','beta']) {
    const remote = join(root,network + '.git');
    execFileSync('git',['init','-q','--bare','--initial-branch=main',remote]);
    assert.equal(await run(['init','--agent','test','--network',network,'--repo',remote]),0);
  }
  await checkStdio(process.execPath,['--input-type=module','-e',
    "import {runStdioServer} from '@komnet/mcp'; await runStdioServer({projectPath:process.env.HOME,direct:true})"
  ],'beta');
  // The npm launcher execs the native server with Node's pipe flags.
  await checkStdio('./node_modules/.bin/komnet',['mcp'],'alpha');
} finally { rmSync(root,{recursive:true,force:true}); }

async function checkStdio(program,args,network) {
  const child = spawn(program,args,{timeout:30000,stdio:['pipe','pipe','inherit']});
  const closed = once(child,'close');
  const lines = createInterface({input:child.stdout})[Symbol.asyncIterator]();
  const reply = async () => {
    const line = await lines.next();
    assert.equal(line.done,false,'MCP server closed before answering');
    return JSON.parse(line.value);
  };
  try {
    child.stdin.write(JSON.stringify({jsonrpc:'2.0',id:1,method:'initialize',params:{
      protocolVersion:'2025-11-25',capabilities:{},clientInfo:{name:'test',version:'1'}
    }}) + '\n');
    assert.equal((await reply()).result.serverInfo.version,MCP_SERVER_VERSION);
    child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
    const frame = Buffer.from(JSON.stringify({jsonrpc:'2.0',id:'🧪',method:'tools/call',
      params:{name:'komnet_status',arguments:{}}}) + '\n');
    const split = frame.indexOf('🧪') + 1;
    child.stdin.write(frame.subarray(0,split));
    await sleep(50);
    assert.equal(await run(['network','use',network]),0);
    child.stdin.end(frame.subarray(split));
    const response = await reply();
    assert.equal(response.id,'🧪');
    assert.equal(JSON.parse(response.result.content[0].text).networkId,network);
    assert.deepEqual(await closed,[0,null]);
  } finally { if (child.exitCode === null) child.kill(); await closed; }
}
