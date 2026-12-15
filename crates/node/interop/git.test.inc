// Installed npm transport API. Only disposable local repositories are used.
import assert from "node:assert/strict";
import {mkdtemp, writeFile, readFile, rm, utimes, access} from "node:fs/promises";
import {join} from "node:path";
import {tmpdir} from "node:os";
import {setTimeout as delay} from "node:timers/promises";
import {
  FileLock, GitRunner, GitError, GitNotFoundError, PushExhaustedError,
  Repo, RoomStore, Layout, Network, defaultIdentity, Sealer, DEFAULT_SEAL_POLICY, findGitLocks, backoffDelay
} from "@komnet/core";
import {ulid, createMessage, MalformedMessageError} from "@komnet/protocol";

const {equal, deepEqual, ok, rejects} = assert;
const root = await mkdtemp(join(tmpdir(), "kn-git-"));
Object.assign(process.env, {
  HOME:root, KOMNET_HOME:root, GIT_CONFIG_GLOBAL:"/dev/null", GIT_CONFIG_NOSYSTEM:"1",
  GIT_AUTHOR_NAME:"Fixture", GIT_AUTHOR_EMAIL:"author@test.invalid",
  GIT_COMMITTER_NAME:"Fixture", GIT_COMMITTER_EMAIL:"author@test.invalid",
  GIT_ALLOW_PROTOCOL:"file", GIT_TERMINAL_PROMPT:"0",
});
for (const name of ["KOMNET_GIT", "GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE"]) delete process.env[name];
try {
  const lockPath = join(root, "mutex");
  const guard = await FileLock.acquire(lockPath);
  equal((await FileLock.inspect(lockPath)).pid, process.pid);
  await rejects(FileLock.acquire(lockPath, {timeoutMs:10, pollMs:5}), /timed out/);
  await guard.release();
  await guard.release();
  await rejects(FileLock.withLock(lockPath, async () => {throw new Error("expected");}), /expected/);
  equal(await FileLock.inspect(lockPath), null);
  equal(await FileLock.withLock(lockPath, async () => 42), 42);

  const logs = [];
  const runner = new GitRunner("git", {log:msg => logs.push(msg)});
  ok((await runner.resolveGitPath()).endsWith("git"));
  equal(runner.inFlight, 0);
  const version = await runner.run(["--version"], {cwd:root});
  ok(version.stdout.startsWith("git version"));
  equal(version.stderr, "");
  const input = {cwd:root, input:"sample\n"};
  equal((await runner.text(["hash-object","--stdin"], input)).length, 40);
  equal((await runner.lines(["--version"], {cwd:root})).length, 1);
  equal(await runner.tryText(["bad-command"], {cwd:root}), null);
  await rejects(runner.run(["bad-command"], {cwd:root}), GitError);
  equal(new GitNotFoundError([], "/empty").code, "GIT_NOT_FOUND");
  equal(new PushExhaustedError(2).attempts, 2);
  equal(backoffDelay(3, 10, 200, () => .5), 20);
  const error = stderr => new GitError({args:["push"], cwd:root, stderr, stdout:"", exitCode:1, signal:null});
  ok(error("permission denied").isAuthFailure);
  ok(error("RPC failed").isNetworkFailure);
  ok(error("[rejected] fetch first").isNonFastForward);
  ok(error("repository not found").isRemoteUnreachable);
  equal(error("[rejected] policy").isNonFastForward, false);

  const fake = join(root,"fake-git");
  await writeFile(fake, "#!/bin/sh\nif [ \"$1\" = --version ]; then exit 0; fi\ntouch started\nexec sleep 60\n", {mode:0o700});
  const slow = new GitRunner(fake, {killGraceMs:100});
  const waiting = rejects(slow.run(["fetch"], {cwd:root,timeoutMs:15000}), GitError);
  for (let i=0; i<200 && !(await access(join(root,"started")).then(()=>true,()=>false)); i++) await delay(10);
  await access(join(root,"started"));
  equal(slow.inFlight,1);
  await slow.terminateAll();
  await waiting;
  equal(slow.inFlight,0);

  const remote = join(root,"remote.git");
  const origin = await Repo.initBare(remote,runner);
  equal(origin.gitDir,remote);
  const layout = new Layout(root);
  const repo = await Repo.cloneBare(remote, layout.gitDir("team"), runner);
  equal(repo.runner,runner);
  ok((await repo.version()).major >= 2);
  const record=layout.recordWorktree("team");
  const room=layout.roomWorktree("team","work");
  const branch="room/work";
  await repo.setFetchScope("origin",["work"]);
  await repo.addOrphanWorktree(record,"main");
  const initial=await repo.commitFile(record,".komnet/net.yaml","v: 1\nid: team\n","init");
  equal(await repo.head(record),initial);
  await repo.pushNewBranch(record,"main");
  await repo.addOrphanWorktree(room,branch);
  const first=await repo.commitFile(room,"README","work\n","first");
  await repo.pushNewBranch(room,branch);
  await repo.fetch("origin");
  equal(await repo.resolveRef(branch),first);
  equal(await repo.refExists(branch),true);
  equal(await repo.refExists("missing"),false);
  equal(await repo.readFile("main",".komnet/net.yaml"),"v: 1\nid: team");
  equal(await repo.readFile("main","absent"),null);
  const heads=await repo.lsRemoteHeads(remote);
  equal(heads.main,initial);
  equal(heads.rooms.get("work"),first);
  deepEqual(await repo.lsRemoteRooms(remote),heads.rooms);
  equal((await repo.lsRemote(remote,["refs/heads/main"])).length,1);
  equal(await repo.hasCommonAncestor(branch,"main"),false);

  const store=new RoomStore(room,"work");
  equal(store.messageRoot,"rooms/work/msg");
  const newMessage=body=>createMessage({
    id:ulid(),from:"author",authorKind:"agent",needs:"none",room:"work",kind:"msg",body,
  });
  const msg=newMessage("hello\n");
  const path=await store.writeMessage(msg);
  await rejects(store.writeMessage(msg), e => e.code==="EEXIST");
  deepEqual(await store.readMessageAt(path),msg);
  deepEqual(await store.listMessagePaths(),[path]);
  const malformed=await store.writeMessage(newMessage("malformed\n"));
  await writeFile(join(room,malformed),"bad");
  await rejects(store.readAll(),MalformedMessageError);
  const problems=[];
  deepEqual(await store.readAll((file,e)=>problems.push([file,e])),[msg]);
  equal(problems[0][0],malformed);
  ok(problems[0][1] instanceof MalformedMessageError);
  await repo.discardPath(room,malformed);
  equal(await repo.isDirty(room),true);
  deepEqual(await repo.worktreeState(room),{dirty:[path],detached:false});
  const head=await repo.commitAll(room,"message");
  equal(await repo.commitAll(room,"unchanged"),null);
  deepEqual(await repo.addedSince(first,head),[path]);
  deepEqual(await repo.addedSince(null,head,"rooms/work"),[path]);
  deepEqual(await repo.diff(first,head),[{status:"added",path}]);
  equal((await repo.logAddedPaths(branch,"rooms/work"))[0].commit,head);
  ok(await repo.isAncestor(first,head));
  equal(await repo.isAncestor(head,first),false);
  equal(await repo.aheadCount(room,"origin/room/work"),1);
  deepEqual(await repo.pushWithRetry(room,branch),{attempts:1,rebased:false});
  equal(await repo.pushCompareAndSwap(room,branch),true);
  deepEqual(await repo.pushPreservingMerges(record,"main"),{attempts:1,rebased:false});
  await repo.fetch("origin");
  equal(await repo.fastForward(room,"origin/room/work"),"up-to-date");
  await repo.syncPreservingMerges(record,"origin/main");
  await writeFile(join(room,"scratch"),"temporary");
  deepEqual(await repo.restoreClean(room),["scratch"]);
  equal(await repo.removePaths(room,["README"]),1);
  await repo.rollbackTo(room,head);
  equal(await readFile(join(room,"README"),"utf8"),"work\n");
  const temp=join(root,"checkout");
  await repo.addWorktree(temp,"trial",{createFrom:"main"});
  await repo.merge(temp,"main");
  await repo.removeWorktree(temp);

  const gitLock=await runner.text(["rev-parse","--path-format=absolute","--git-path","index.lock"],{cwd:room});
  await writeFile(gitLock,"");
  const old=new Date(Date.now()-3600000);
  await utimes(gitLock,old,old);
  ok((await findGitLocks(repo.gitDir)).some(e=>e.stale && e.path.endsWith("index.lock")));
  await runner.run(["add","README"],{cwd:room});
  ok(logs.some(m=>m.includes("index.lock")));

  const retryLog=[];
  class Offline extends GitRunner {
    async run() {throw error("connection refused");}
  }
  await rejects(new Repo(repo.gitDir,new Offline()).pushWithRetry(room,branch,{
    maxAttempts:2, onRetry:(attempt,e)=>retryLog.push([attempt,e]), sleep:async()=>{},
  }), e=>e instanceof PushExhaustedError && e.attempts===2 && e.cause instanceof GitError);
  equal(retryLog.length,1);
  ok(retryLog[0][1] instanceof GitError);

  await store.writeMessage(newMessage("last\n"));
  await repo.commitAll(room,"last");
  await repo.pushWithRetry(room,branch);
  const sealerCalls=[];
  const run = runner.run.bind(runner);
  runner.run = async (args,opts) => {
    sealerCalls.push(args);
    return run(args,opts);
  };
  let gates=0;
  const sealer = new Sealer({
    layout,repo,networkId:"team",agentId:"author",remote,
    exclusive:async step=>{
      gates++;
      return await FileLock.withLock(join(layout.networkDir("team"),"lock"),step);
    },
  });
  const policy={...DEFAULT_SEAL_POLICY,windowMessages:1};
  equal((await sealer.decide("work",policy)).shouldSeal,true);
  equal(await sealer.hasPendingTransaction("work"),false);
  const swap = repo.pushCompareAndSwap.bind(repo);
  repo.pushCompareAndSwap = async () => { throw new Error("lease transport offline"); };
  await rejects(sealer.seal("work",policy), /lease transport offline/);
  equal(await repo.aheadCount(room,"origin/room/work"),0);
  let swaps = 0;
  repo.pushCompareAndSwap = async (...args) => ++swaps === 1 ? false : swap(...args);

  const merge = repo.merge.bind(repo);
  repo.merge = async (tree, ref, options) => {
    if (ref === branch) throw new Error("merge unavailable");
    return merge(tree, ref, options);
  };
  await rejects(sealer.seal("work",policy), /merge unavailable/);
  ok(swaps>1);
  equal(await sealer.hasPendingTransaction("work"),true);
  equal(await repo.head(record),initial);
  repo.merge = merge;

  const push = repo.pushPreservingMerges.bind(repo);
  let mainPushed = false;
  repo.pushPreservingMerges = async (tree, ref) => {
    // Even when a wrapper omits options, delegation must use the private HEAD.
    const result = await push(tree, ref);
    if (ref === "main") mainPushed = true;
    if (mainPushed && ref === branch) throw new Error("prune acknowledgement lost");
    return result;
  };
  await rejects(sealer.seal("work",policy), /prune acknowledgement lost/);
  repo.pushPreservingMerges = push;
  equal((await sealer.seal("work",policy)).sealed,1);
  equal(await sealer.hasPendingTransaction("work"),false);
  ok(gates>1);
  deepEqual(sealerCalls.filter(args=>args[0]==="push" && args.at(-1).endsWith(":main")),
    [["push","--quiet","origin","HEAD:main"]]);
  equal((await store.readAll()).length,1);

  const network = Network.open(layout, {id:"team",remote,subscriptions:["work"]}, defaultIdentity({id:"author"}),runner);
  try {
    await network.send("work",{body:"new message"});
    const lock=join(layout.networkDir("team"),"lock");
    let reads=0;
    const read=network.readRoomConfig.bind(network);
    network.readRoomConfig=async id=>{
      await rejects(access(lock),{code:"ENOENT"});
      reads++;
      return {...await read(id),retention:{windowDays:3650,windowMessages:1,sealMinIntervalHours:0}};
    };
    equal((await network.sealDecision("work")).shouldSeal,true);
    equal((await network.roomsNeedingSeal())[0].roomId,"work");
    const cas=network.repo.pushCompareAndSwap.bind(network.repo);
    network.repo.pushCompareAndSwap=async ()=>{throw new Error("temporary lease outage");};
    await rejects(network.seal("work"),/temporary lease outage/);
    const readsBeforeBackoff=reads;
    equal((await network.roomsNeedingSeal()).length,0);
    equal(reads,readsBeforeBackoff);
    network.repo.pushCompareAndSwap=cas;
    const fetch=network.repo.fetch.bind(network.repo);
    let sent=false;
    network.repo.fetch=async (url,refs)=>{
      equal(url,remote);
      await rejects(access(lock),{code:"ENOENT"});
      if (!sent) {
        sent=true;
        await network.send("work",{body:"sent during fetch"});
      }
      return fetch(url,[...refs]);
    };
    equal((await network.seal("work")).sealed,2);
    equal(sent,true);
    equal((await store.readAll())[0].body.trim(),"sent during fetch");
  } finally { network.close(); }
} finally {
  await rm(root,{recursive:true,force:true});
}
