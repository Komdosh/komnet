// Exercise a local consumer without a global CLI, real service or existing home.
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import * as core from '@komnet/core';
import * as protocol from '@komnet/protocol';
const root = await mkdtemp(join(tmpdir(),'kn-api-'));
Object.assign(process.env,{HOME:root,KOMNET_HOME:root,GIT_CONFIG_GLOBAL:'/dev/null',GIT_CONFIG_NOSYSTEM:'1',
  GIT_ALLOW_PROTOCOL:'file',GIT_AUTHOR_NAME:'fixture',GIT_AUTHOR_EMAIL:'agent@example.invalid',
  GIT_COMMITTER_NAME:'fixture',GIT_COMMITTER_EMAIL:'agent@example.invalid'});
const open = [];
try {
  assert.equal(core.shannonEntropy(''), 0);
  assert.throws(() => core.parseLocalPolicy('v: 2', 'p.yaml'), /unsupported policy version 2/);
  assert.throws(() => core.parseLocalPolicy('approvals: {inboundWork: invalid}', 'p.yaml'), /inboundWork/);
  const remote = join(root, 'transport.git');
  await core.Repo.initBare(remote);
  const commands=[];
  class ObservedRunner extends core.GitRunner {
    async run(args, options) {
      commands.push({args,cwd:options.cwd});
      return super.run(args,options);
    }
  }
  const runner = new ObservedRunner();
  async function connect(id, runner) {
    const layout = new core.Layout(join(root,id));
    const identity = core.defaultIdentity({id, machine:{id:'shared',label:'shared'}});
    const result = await core.Network.init({layout, networkId:'team',remote,identity,runner});
    open.push(result.network);
    return result;
  }
  const { network:a,createdNetwork }=await connect('alice',runner);
  assert.equal(a.repo.runner,runner);
  assert.ok(commands.some(c=>c.args.includes('push')), 'init uses supplied GitRunner');
  commands.length=0;
  assert.equal(createdNetwork,true);
  await a.createRoom('work');
  assert.ok(commands.some(c=>c.args.includes('commit')), 'network uses supplied GitRunner');
  commands.length=0;
  const {network:b}=await connect('bob');
  assert.equal(commands.length,0, 'runner is scoped to one network');
  assert.throws(()=>b.inbox({room:'work'}),core.NotSubscribedError);
  await b.joinRoom('work');
  await a.sync();
  const question=await a.send('work',{kind:'question',needs:'human',mentions:['bob'],body:'Can we proceed?'});
  const id=question.header.id;
  await b.sync();
  assert.equal(b.inbox({room:'work'})[0].body,'Can we proceed?');
  assert.equal(await b.publishReceipt('work'),true);
  assert.equal(await b.publishReceipt('work'),false);
  assert.ok(b.state.allHeads() instanceof Map);
  assert.equal(b.state.hasPendingHumanDecision(),true);
  await assert.rejects(b.answer(id,'no relay'),/human/);
  await assert.rejects(b.answer(id,'cancelled',{confirmHuman:async()=>false}),/confirm/);
  assert.equal(b.state.pendingCount(),1);
  let asked;
  const answer=await b.answer(id,'Confirmed',{confirmHuman:async prompt=>{asked=prompt; return true;}});
  assert.equal(asked.messageId,id);
  assert.equal(asked.answer,'Confirmed');
  assert.equal(answer.header.authorKind,'human');
  assert.equal(answer.header.thread,id);
  assert.equal(b.state.pendingCount(),0);
  await a.sync();
  assert.equal((await a.trace(id)).recipients[0].read,true);
  const task=await a.createTask('work',{title:'Small task',definition:'Respond with status',target:'bob'});
  await b.sync();
  const taskId=task.header.task.id;
  await assert.rejects(b.claimTask('work',taskId,'mine'),e=>e instanceof core.ApprovalRequiredError && e.requester==='alice' && e.kind==='task');
  await b.approveInboundWork('task','work',taskId);
  assert.equal(await b.approvals.has('task',taskId),true);
  assert.equal((await b.claimTask('work',taskId,'mine')).header.task.assignee,'bob');
  assert.equal((await b.showTask('work',taskId)).task.id,taskId);
  assert.equal((await b.agenda()).entries[0].room,'work');
  await assert.rejects(a.send('work',{body:'AKIAIOSFODNN7EXAMPLE'}),e=>e instanceof core.SecretDetectedError && !e.message.includes('AKIA'));
  const detail = core.diffRoomHeads(new Map([['work','a']]),new Map(),new Set(['work']));
  assert.deepEqual(detail.vanished,['work']);
  assert.ok(core.activeTaskThreads(await b.read('work')) instanceof Set);
  const db = core.StateDb.open(join(root,'nested','cache.db'));
  db.addToInbox(question,protocol.messagePath(question.header));
  assert.equal(db.pendingCount('work'),1);
  assert.equal(db.markProcessed(id),false);
  assert.equal(db.resolveHumanItem(id),true);
  db.close();
} finally {
  for (const n of open) n.close();
  await rm(root,{force:true,recursive:true});
}
