// Node-only compatibility. The native engine requests JS callbacks explicitly
// so injected runners and retry hooks keep working across asynchronous calls.
import { AsyncLocalStorage } from "node:async_hooks";
import { MalformedMessageError as StoreParseError, UnsupportedVersionError as StoreVersionError } from "@komnet/protocol";

export class GitError extends Error {
  constructor({args, exitCode, signal, stderr, stdout, cwd}) {
    const detail = stderr.trim() || stdout.trim() || "no output";
    super(`git ${args.join(" ")} failed (${exitCode ?? signal}): ${detail}`);
    Object.assign(this, {name:"GitError", args, exitCode, signal, stderr, stdout, cwd});
  }
  get isNonFastForward() { return call("git.classify", this).isNonFastForward; }
  get isAuthFailure() { return call("git.classify", this).isAuthFailure; }
  get isNetworkFailure() { return call("git.classify", this).isNetworkFailure; }
  get isRemoteUnreachable() { return call("git.classify", this).isRemoteUnreachable; }
}

export class GitNotFoundError extends Error {
  constructor(tried, path) {
    super(`git not found — tried ${tried.join(", ")}. Check the inherited PATH=${path || "(empty)"}. Set KOMNET_GIT=/full/path/to/git, then run komnet doctor.`);
    this.name = "GitNotFoundError";
    this.code = "GIT_NOT_FOUND";
  }
}

export class PushExhaustedError extends Error {
  constructor(attempts, cause) {
    super(`push did not converge after ${attempts} attempts`, {cause});
    this.name = "PushExhaustedError";
    this.attempts = attempts;
  }
}

function gitException(error) {
  if (error.name === "GitError") return new GitError(error);
  if (error.name === "PushExhaustedError") {
    return new PushExhaustedError(error.attempts, error.cause ? gitException(error.cause) : undefined);
  }
  const result = Object.assign(new Error(error.message), error);
  if (error.code === "GIT_NOT_FOUND") {
    Object.setPrototypeOf(result, GitNotFoundError.prototype);
    result.name = "GitNotFoundError";
  }
  return result;
}

export const findGitLocks = (...args) => invoke("git.locks", ...args);
export const backoffDelay = (attempt, base, cap, rand = Math.random) =>
  call("git.backoff", attempt, base, cap, rand());

export class GitRunner {
  #running = new Map();
  #binary;
  #options;
  constructor(gitPath = "git", options = {}) {
    this.gitPath = gitPath;
    this.log = options.log;
    this.#options = {killGraceMs:options.killGraceMs, staleLockMs:options.staleLockMs};
  }
  get inFlight() { return this.#running.size; }
  async resolveGitPath() {
    this.#binary ??= invoke("git.runner.resolve", this.gitPath).catch(e => { throw gitException(e); });
    return this.#binary;
  }
  async run(args, options) {
    const job = call("git.runner.begin");
    const result = this.resolveGitPath().then(binary =>
      invoke("git.runner.run", binary, args, options, {...this.#options, job}));
    this.#running.set(job, result);
    try {
      const {value, log, error} = await result;
      if (log) this.log?.(log);
      if (error) throw new GitError(error);
      return value;
    } finally {
      this.#running.delete(job);
      call("git.runner.end", job);
    }
  }
  async terminateAll() {
    call("git.runner.terminate", [...this.#running.keys()]);
    await Promise.allSettled(this.#running.values());
  }
  async text(args, options) {
    return call("git.runner.text", (await this.run(args, options)).stdout);
  }
  async lines(args, options) {
    return call("git.runner.lines", (await this.run(args, options)).stdout);
  }
  async tryText(args, options) {
    try { return await this.text(args, options); }
    catch (error) { if (error instanceof GitError) return null; throw error; }
  }
}

export class FileLock {
  #token;
  constructor(path, token) {this.path = path; this.#token = token;}
  static async acquire(path, options) {
    return new FileLock(path, await invoke("git.lock.acquire", path, options));
  }
  static inspect(path, staleMs) {return invoke("git.lock.inspect", path, staleMs);}
  async release() {await invoke("git.lock.release", this.#token);}
  static async withLock(path, fn, options) {
    const guard = await FileLock.acquire(path, options);
    try {return await fn();}
    finally {await guard.release();}
  }
}

function storeException(error) {
  if (error.code === "MALFORMED_MESSAGE") return new StoreParseError(error.message, error.path ?? error.source);
  if (error.code === "UNSUPPORTED_VERSION") return new StoreVersionError(error.version);
  return Object.assign(new Error(error.message), error);
}

export class RoomStore {
  constructor(worktree, roomId) {Object.assign(this, {worktree, roomId});}
  get messageRoot() {return call("git.store.messageRoot", this.worktree, this.roomId);}
  async #store(name, ...args) {
    try {return await invoke("git.store." + name, this.worktree, this.roomId, ...args);}
    catch (error) {throw storeException(error);}
  }
  listMessagePaths() {return this.#store("listMessagePaths");}
  readMessageAt(path) {return this.#store("readMessageAt", path);}
  writeMessage(message) {return this.#store("writeMessage", message);}
  async readAll(onError) {
    const {messages, errors} = await this.#store("readAll", onError !== undefined);
    for (const error of errors) onError(error.path, storeException(error));
    return messages;
  }
}

// An override may forward to the original Repo method, omit options or throw
// after a successful push. Bind delegation to this step's exact command even
// when other JS callers are concurrently using the same Repo.
const repoStep = new AsyncLocalStorage();
async function runRepoStep(repo, {method, args, value}, run) {
  let pending;
  let active = true;
  async function execute(tree, ref) {
    if (!active || tree !== args[0] || JSON.stringify(ref) !== JSON.stringify(args[1])) throw new Error("unexpected seal operation");
    pending ??= Promise.resolve().then(run);
    try { await pending; }
    catch (error) {
      if (method === "pushCompareAndSwap" && error instanceof GitError && error.isNonFastForward) return false;
      throw error;
    }
    return value;
  }
  try {
    const result = await repoStep.run({repo, method, execute}, () => repo[method](...args));
    if (method === "pushCompareAndSwap" && result === false) return {rejected:true};
    if (!pending) throw new Error("Repo." + method + " did not perform the seal step");
    return await pending;
  } finally {
    active = false;
    // Do not race rollback against a delegate that threw without awaiting Git.
    if (pending) await pending.catch(() => {});
  }
}

export class Repo {
  constructor(gitDir, runner = new GitRunner()) {Object.assign(this, {gitDir, runner});}
  async #request(method, args) {
    const delegated = repoStep.getStore();
    if (delegated?.repo === this && delegated.method === method) return delegated.execute(...args);
    let step = await invoke("git.repo.start", this.gitDir, method, args);
    while (step.request) {
      const request = step.request;
      let response;
      try {
        if (request.method === "retry") {
          args[2]?.onRetry?.(request.attempt, gitException(request.error));
          const sleep = args[2]?.sleep ?? (ms => new Promise(resolve => setTimeout(resolve, ms)));
          await sleep(request.delay);
          response = {};
        } else {
          response = {value: await this.runner.run(request.args, request.options)};
        }
      } catch (e) {
        response = {error:{...e, name:e.name, message:e.message}};
      }
      step = await invoke("git.repo.resume", step.job, response);
    }
    if (step.failure) throw gitException(step.failure);
    return step.value;
  }
  static async cloneBare(remote, gitDir, runner) {
    const repo = new Repo(gitDir, runner);
    await repo.#request("cloneBare", [remote]);
    return repo;
  }
  static async initBare(gitDir, runner) {
    const repo = new Repo(gitDir, runner);
    await repo.#request("initBare", []);
    return repo;
  }
  async lsRemoteRooms(...args) {return new Map(await this.#request("lsRemoteRooms", args));}
  async lsRemoteHeads(...args) {
    const {main, rooms} = await this.#request("lsRemoteHeads", args);
    return {main, rooms:new Map(rooms)};
  }
  lsRemote(...args) {return this.#request("lsRemote", args);}
  resolveRef(...args) {return this.#request("resolveRef", args);}
  refExists(...args) {return this.#request("refExists", args);}
  async setFetchScope(...args) {await this.#request("setFetchScope", args);}
  async addWorktree(...args) {await this.#request("addWorktree", args);}
  async addOrphanWorktree(...args) {await this.#request("addOrphanWorktree", args);}
  fastForward(...args) {return this.#request("fastForward", args);}
  async syncPreservingMerges(...args) {await this.#request("syncPreservingMerges", args);}
  version(...args) {return this.#request("version", args);}
  async removeWorktree(...args) {await this.#request("removeWorktree", args);}
  diff(...args) {return this.#request("diff", args);}
  addedSince(...args) {return this.#request("addedSince", args);}
  logAddedPaths(...args) {return this.#request("logAddedPaths", args);}
  readFile(...args) {return this.#request("readFile", args);}
  commitFile(...args) {return this.#request("commitFile", args);}
  async discardPath(...args) {await this.#request("discardPath", args);}
  head(...args) {return this.#request("head", args);}
  worktreeState(...args) {return this.#request("worktreeState", args);}
  restoreClean(...args) {return this.#request("restoreClean", args);}
  async rollbackTo(...args) {await this.#request("rollbackTo", args);}
  async merge(...args) {await this.#request("merge", args);}
  removePaths(...args) {return this.#request("removePaths", args);}
  isDirty(...args) {return this.#request("isDirty", args);}
  commitAll(...args) {return this.#request("commitAll", args);}
  async fetch(...args) {await this.#request("fetch", args);}
  pushWithRetry(...args) {return this.#request("pushWithRetry", args);}
  pushPreservingMerges(...args) {return this.#request("pushPreservingMerges", args);}
  pushCompareAndSwap(...args) {return this.#request("pushCompareAndSwap", args);}
  aheadCount(...args) {return this.#request("aheadCount", args);}
  hasCommonAncestor(...args) {return this.#request("hasCommonAncestor", args);}
  isAncestor(...args) {return this.#request("isAncestor", args);}
  async pushNewBranch(...args) {await this.#request("pushNewBranch", args);}
}

export class Sealer {
  #options;
  #repo;
  #log;
  #exclusive;
  constructor({repo, layout, networkId, agentId, remote, log, exclusive}) {
    this.#repo = repo;
    this.#options = {gitDir:repo.gitDir, home:layout.root, networkId, agentId, remote};
    this.#log = log;
    this.#exclusive = exclusive ?? (log ? step =>
      FileLock.withLock(layout.networkDir(networkId) + "/lock", step, {timeoutMs:600000}) : undefined);
  }
  decide(...args) {return invokeNetwork(this.#repo, "git.sealer.decide", this.#options, ...args);}
  hasPendingTransaction(...args) {return invokeNetwork(this.#repo, "git.sealer.hasPendingTransaction", this.#options, ...args);}
  async seal(...args) {
    if (!this.#exclusive) return invokeNetwork(this.#repo, "git.sealer.seal", this.#options, ...args);
    let event = await invokeNetwork(this.#repo, "git.sealer.begin", this.#options, ...args);
    const logs = () => {for (const line of event.logs) this.#log?.(line);};
    while (event.job) {
      const job = event.job;
      try {
        logs();
        await this.#exclusive(async () => {
          event = await invokeNetwork(this.#repo, "git.sealer.resume", job);
          logs();
        });
        if (!event.release) throw new Error("Sealer exclusive did not run its step");
        event = await invokeNetwork(this.#repo, "git.sealer.resume", job);
      } catch (error) {
        await invokeNetwork(this.#repo, "git.sealer.cancel", job);
        throw error;
      }
    }
    logs();
    return event.value;
  }
}
