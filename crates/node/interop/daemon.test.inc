import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { Layout, loadConfig, resolveNetwork } from '@komnet/core';
import * as d from '@komnet/daemon';
import { run } from 'komnet';

const root = mkdtempSync('/tmp/kn-');
const layout = new Layout(join(root, 'test'));
const remote = join(root, 'transport.git');
const log = [];
const daemon = new d.Daemon({layout, notifier:'none', autoSync:false, log:line=>log.push(line)});
try {
  Object.assign(process.env, {
    HOME:root, KOMNET_HOME:layout.root, GIT_CONFIG_GLOBAL:'/dev/null',
    GIT_CONFIG_NOSYSTEM:'1', GIT_ALLOW_PROTOCOL:'file', GIT_TERMINAL_PROMPT:'0',
    GIT_AUTHOR_EMAIL:'agent@komnet.invalid', GIT_COMMITTER_EMAIL:'agent@komnet.invalid',
    GIT_AUTHOR_NAME:'Komnet test', GIT_COMMITTER_NAME:'Komnet test',
  });
  delete process.env.KOMNET_AGENT;
  execFileSync('git',['init','-q','--bare','--initial-branch=main',remote]);
  assert.equal(await run(['init','--agent','test','--network','team','--repo',remote]),0);
  assert.equal(d.IPC_PROTOCOL_VERSION,1);
  assert.equal(d.METHODS.length,61);
  for (const name of ['waiting', 'who', 'stats']) assert.ok(d.METHODS.includes(name));
  for (const method of d.METHODS) {
    assert.ok(d.isMethod(method));
    assert.equal(d.isDaemonOnlyMethod(method),d.DAEMON_ONLY_METHODS.includes(method));
  }
  const framer = new d.LineFramer(80);
  const request = d.encode({id:1,method:'ping',params:{}});
  assert.deepEqual(framer.push(request.slice(0,4)),[]);
  assert.deepEqual(framer.push(request.slice(4)),[request.trim()]);
  assert.throws(()=>framer.push('x'.repeat(81)),/maximum length/);
  assert.ok(d.renderUnit('systemd','/bin/komnet',['daemon','run']).includes('Restart=on-failure'));
  assert.ok(d.unitPath(d.detectSupervisor()).startsWith(root));
  assert.equal(d.sanitize('message\nhead'), 'message head');
  assert.equal(d.shouldNotify({needs:'none',priority:'blocking',directlyMentioned:false,sessionLive:true}),true);
  const file=join(root,'NOTICE.txt');
  await d.createNotifier('file',file).notify({title:'Private test',body:'Description'});
  assert.match(readFileSync(file,'utf8'), /Private test.*Description/);
  // Hold a request open until the caller closes its connection.
  const idle = createServer();
  const path = join(root,'idle.sock');
  idle.listen(path);
  await once(idle,'listening');
  const connection = once(idle,'connection');
  const waiting = await d.DaemonClient.connect(path);
  const [peer] = await connection;
  try {
    const sent = [];
    const input = new d.LineFramer();
    peer.setEncoding('utf8');
    peer.on('data', chunk => {
      for (const line of input.push(chunk)) {
        sent.push(JSON.parse(line));
        if (sent.length === 3) {
          // A late reply cannot satisfy a later caller on this socket.
          peer.write(d.encode({id:sent[1].id,ok:true,result:'late'}));
          peer.write(d.encode({id:sent[2].id,ok:true,result:'current'}));
        }
      }
    });
    const received = once(peer,'data',{signal:AbortSignal.timeout(5000)});
    const pending = assert.rejects(waiting.request('ping',{},undefined,5000),/client closed/);
    await received;
    const expired = assert.rejects(waiting.request('status',{},undefined,200),/within 200ms/);
    assert.equal(await Promise.race([expired,sleep(1500,'timeout',{ref:false})]),undefined);
    assert.equal(await waiting.request('status',{},undefined,1500),'current');
    assert.deepEqual(sent.map(r=>r.method),['ping','status','status']);
    assert.equal(new Set(sent.map(r=>r.id)).size,3);
    const disconnected = once(peer,'end');
    waiting.close();
    waiting.close();
    const cancelled = Promise.all([pending,disconnected]).then(() => true);
    assert.equal(await Promise.race([cancelled,sleep(2000,false,{ref:false})]),true);
    await assert.rejects(waiting.request('ping'),/daemon client is closed/);
  } finally { waiting.close(); peer.destroy(); idle.close(); }
  await assert.rejects(d.DaemonClient.connect(layout.socketPath),d.DaemonUnavailableError);
  const direct = await d.openBackend({layout,forceDirect:true});
  assert.equal(direct.mode,'direct');
  assert.equal((await direct.networks())[0].id,'team');
  for (const method of d.DAEMON_ONLY_METHODS) await assert.rejects(direct.call(method),/running daemon/);
  await direct.close();
  const closed = daemon.closed;
  assert.ok(closed instanceof Promise);
  let stopped = false;
  closed.then(() => { stopped = true; });
  await daemon.start();
  assert.equal(daemon.closed,closed);
  assert.equal(stopped,false);
  assert.ok(await d.DaemonClient.isAlive(daemon.socketPath));
  assert.equal(daemon.sessionLive,false);
  const client = await d.DaemonClient.connect(daemon.socketPath);
  try {
    assert.equal(await client.identity(),'test');
    await client.openSession(undefined,'team');
    assert.equal(daemon.sessionLive,true);
    const wait = client.request('waitInbox',{query:{timeoutMs:2000}},'team',5000);
    await sleep(100);
    assert.equal((await client.request('ping',{},undefined,1000)).pong,true);
    assert.equal(await Promise.race([wait,sleep(0,'pending')]),'pending');
    assert.equal((await wait).timedOut,true);
    assert.equal(daemon.sessionLive,true);
    assert.equal(daemon.agentNearby,true);
    await assert.rejects(client.request('unknownMethod'),e=>e instanceof d.DaemonRequestError && e.code==='UNKNOWN_METHOD');
    const be = await d.openBackend({layout});
    assert.equal(be.mode,'daemon');
    assert.equal((await be.call('status')).networkId,'team');
    await be.close();
  } finally { client.close(); }

  // The host process is in another bound folder. A supplied project either
  // pins its own network or follows the default across config reloads.
  const second = join(root,'second.git');
  execFileSync('git',['init','-q','--bare','--initial-branch=main',second]);
  assert.equal(await run(['init','--agent','test','--network','other','--repo',second]),0);
  const folder = name => realpathSync(mkdtempSync(join(root,name)));
  const host = folder('host'), bound = folder('bound'), unbound = folder('unbound');
  assert.equal(await run(['project','bind',host,'--network','other','--role','Host']),0);
  assert.equal(await run(['project','bind',bound,'--network','team','--role','Project']),0);
  const cwd = process.cwd();
  try {
    process.chdir(host);
    for (const forceDirect of [true,false]) {
      assert.equal(await run(['network','use','team']),0);
      const pinned = await d.openBackend({layout,forceDirect,projectPath:bound,session:!forceDirect});
      const dynamic = await d.openBackend({layout,forceDirect,projectPath:unbound});
      try {
        assert.equal(dynamic.mode,forceDirect ? 'direct' : 'daemon');
        assert.equal(pinned.mode,dynamic.mode);
        assert.equal((await dynamic.call('status')).networkId,'team');
        assert.equal((await pinned.call('status')).networkId,'team');
        assert.equal(await run(['network','use','other']),0);
        assert.equal((await dynamic.call('status')).networkId,'other');
        assert.equal((await dynamic.networks())[0].id,'other');
        assert.equal((await pinned.call('status')).networkId,'team');
        assert.equal((await pinned.networks())[0].id,'team');
        if (!forceDirect) {
          assert.equal(daemon.sessionLive,true);
          const waiting = assert.rejects(pinned.call('waitInbox',{query:{timeoutMs:10000}}),/closed/);
          await sleep(100);
          const reads = Promise.all([pinned.call('status'),pinned.networks(),pinned.call('status',{},'other')]);
          const [current, networks, override] = await Promise.race([reads,sleep(4000,[],{ref:false})]);
          assert.equal(current?.networkId,'team');
          assert.equal(networks[0].id,'team');
          assert.equal(override.networkId,'other');
          await pinned.close();
          assert.equal(await Promise.race([waiting,sleep(2000,'timeout',{ref:false})]),undefined);
          for (let i=0; i<150 && daemon.sessionLive; i++) await sleep(20);
          assert.equal(daemon.sessionLive,false);
        }
        assert.equal(await run(['network','use','team']),0);
        assert.equal((await dynamic.networks())[0].id,'team');
        assert.equal(resolveNetwork(await loadConfig(layout.configPath)).id,'team');
      } finally { await pinned.close(); await dynamic.close(); }
    }
  } finally { process.chdir(cwd); }
  await daemon.stop();
  assert.equal(stopped,true);
  assert.ok(log.some(line=>line.includes('daemon ready')));
  assert.equal(await d.DaemonClient.isAlive(daemon.socketPath),false);
  const remoteStop = new d.Daemon({layout, notifier:'none', autoSync:false});
  try {
    await remoteStop.start();
    const channel = await d.DaemonClient.connect(remoteStop.socketPath);
    try { await channel.request('shutdown'); } finally { channel.close(); }
    assert.equal(await Promise.race([remoteStop.closed, sleep(5000,'timeout',{ref:false})]),undefined);
    assert.equal(await d.DaemonClient.isAlive(remoteStop.socketPath),false);
  } finally { await remoteStop.stop(); }
  let reports=0;
  const loop = new d.SyncLoop({
    network:{state:{lastActivityAt:()=>null,hasPendingHumanDecision:()=>false},async sync(){return {recorded:1}}},
    sessionLive:()=>true,onError:error=>{throw error;},onReport:report=>{reports+=report.recorded;}
  });
  loop.start();
  for(let i=0;i<100 && !reports;i++) await sleep(20);
  await loop.idle();
  assert.equal(loop.state,'hot');
  assert.ok(loop.lastSyncAt>0);
  loop.stop();
  assert.equal(reports,1);
  assert.equal(loop.isRunning,false);
} finally {
  await daemon.stop();
  rmSync(root,{recursive:true,force:true});
}
