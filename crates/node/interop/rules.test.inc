// Public RegExp options must work through the packed module and through send.
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { Network, Layout, Repo, GitRunner, SecretDetectedError, defaultIdentity,
  collectRoomUpdate, scanForSecrets, hasSecrets, describeFindings } from '@komnet/core';

const finding = (column, line=1, rule='custom') => ({rule, line, column});
const options = (pattern, entropyGated=false) => ({extraRules:[{name:'custom', pattern, entropyGated}]});
const line = 'abcdef abcdef';
assert.deepEqual(scanForSecrets(line, options(/abcdef/)), [finding(1)]);
assert.deepEqual(scanForSecrets(line, options(/abcdef/g)), [finding(1),finding(8)]);
assert.deepEqual(scanForSecrets(line, options(/abcdef/gy)), [finding(1)]);
assert.deepEqual(scanForSecrets(line, options(/abcdef/g,true)), []);
assert.equal(hasSecrets(line, options(/abcdef/g,true)), false);
assert.equal(hasSecrets(line, {...options(/abcdef/g,true),minEntropy:2}), true);
assert.equal(hasSecrets(line, {...options(/abcdef/g),minEntropy:100}), true);
assert.deepEqual(scanForSecrets(line, {extraRules:[{name:'credential-assignment', pattern:/abcdef/g}]}),
  [finding(1,1,'credential-assignment'),finding(8,1,'credential-assignment')]);
assert.deepEqual(scanForSecrets(line, options(/(?<= )ABCDEF/gi)), [finding(8)]);
assert.deepEqual(scanForSecrets('👋\r\n👋 abcdef', options(/(?<=👋 )\p{Letter}+/gu)), [finding(4,2)]);
assert.deepEqual(scanForSecrets('xx:example xx:abcdef', options(/xx:(\w+)/gd)), [finding(12)]);
assert.deepEqual(scanForSecrets('xx:abcdef', options(/xx:(\w+)/g,true)), []);
assert.deepEqual(scanForSecrets('abcdef', options(/(?:xx:(\w+)|abcdef)/g)), [finding(1)]);
assert.deepEqual(scanForSecrets('aaabbc aaabbd', options(/(aaabb[a-z])(?= )/g)), [finding(1)]);
const shared=/abcdef/g;
shared.lastIndex=42;
assert.deepEqual(scanForSecrets('abcdef\nabcdef',options(shared)), [finding(1),finding(1,2)]);
assert.equal(shared.lastIndex,0);
const sorted = scanForSecrets('abcdef\n-----BEGIN PRIVATE KEY-----', {
  extraRules:[{name:'next',pattern:/BEGIN/g},{name:'custom',pattern:/abcdef/g}],
});
assert.deepEqual(sorted, [finding(1),finding(1,2,'private-key-block'),finding(6,2,'next')]);
assert.ok(!describeFindings(sorted).includes('abcdef'));

const root = await mkdtemp(join(tmpdir(),'kn-rules-'));
Object.assign(process.env,{HOME:root,KOMNET_HOME:root,GIT_CONFIG_GLOBAL:'/dev/null',
  GIT_CONFIG_NOSYSTEM:'1',GIT_ALLOW_PROTOCOL:'file',GIT_TERMINAL_PROMPT:'0',
  GIT_AUTHOR_NAME:'fixture',GIT_AUTHOR_EMAIL:'agent@example.invalid',
  GIT_COMMITTER_NAME:'fixture',GIT_COMMITTER_EMAIL:'agent@example.invalid'});
let network;
try {
  const calls=[];
  class Runner extends GitRunner {
    async run(args, opts) {
      calls.push(args[0]);
      return super.run(args, opts);
    }
  }
  const remote=join(root,'transport.git');
  await Repo.initBare(remote);
  const identity=defaultIdentity({id:'alice',machine:{id:'shared',label:'shared'}});
  ({network}=await Network.init({layout:new Layout(join(root,'home')),networkId:'team',identity,remote,runner:new Runner()}));
  await network.createRoom('work');
  const body='prefix abcdef';
  const extra=options(/(?<=prefix )\w+/g).extraRules;
  const head=()=>network.repo.resolveRef('refs/heads/room/work');
  const before=await head();
  await assert.rejects(network.send('work',{body},extra),e=>{
    assert.ok(e instanceof SecretDetectedError);
    assert.equal(e.code,'SECRET_DETECTED');
    assert.deepEqual(e.findings,[finding(8)]);
    assert.ok(!JSON.stringify(e).includes('abcdef') && !e.message.includes('abcdef'));
    return true;
  });
  assert.equal(await head(),before);
  await network.send('work',{body},options(/abcdef/g,true).extraRules);
  const posted=await network.send('work',{body,forceUnsafe:'fixture'},extra);
  assert.equal(posted.header.unsafeReason,'fixture');
  const change={roomId:'work',from:before,to:await head()};
  calls.length=0;
  const update=await collectRoomUpdate(network.repo,change);
  assert.equal(update.messages.length,2);
  assert.ok(calls.includes('show'),'collectRoomUpdate must use the supplied GitRunner');
} finally {
  network?.close();
  await rm(root,{recursive:true,force:true});
}
