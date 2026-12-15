export class StateDb {
  #handle;
  constructor(path) { this.#handle = new native.StateHandle(path); }
  static open(path) { return new StateDb(path); }
  #call(method, args) { return unwrap(this.#handle.request(method, JSON.stringify(args))); }
  allHeads() { return new Map(Object.entries(this.#call('allHeads', []))); }
  static {
    for (const method of ['close','getHead','setHead','forgetRoom','addToInbox','listInbox','recordInboxViews','viewedInboxIds','markProcessed','reopenInboxItem','resolveHumanItem','pendingCount','hasPendingHumanDecision','lastActivityAt','getMeta','setMeta']) {
      Object.defineProperty(this.prototype, method, { configurable: true, writable: true,
        value(...args) { return this.#call(method, args) ?? (['getHead','lastActivityAt','getMeta'].includes(method) ? null : undefined); }
      });
    }
  }
}

export class Layout {
  constructor(root) { this.root = call('layout.root', root); }
  static {
    for (const name of ['configPath','policyPath','socketPath','logsDir','inboxDir','agentRegistryRoot','agentsDir','machineIdentityPath']) {
      Object.defineProperty(this.prototype, name, { get() { return call('layout.' + name, this.root); } });
    }
    for (const name of ['networkDir','gitDir','recordWorktree','roomWorktree','statePath','outboxDir','approvalsPath','agentInboxDir','agentHomeDir']) {
      Object.defineProperty(this.prototype, name, { value(...args) { return call('layout.' + name, this.root, ...args); } });
    }
  }
}
export class ApprovalStore {
  constructor(path) { this.path = path; }
  list() { return invoke('approval.list', this.path); }
  has(...args) { return invoke('approval.has', this.path, ...args); }
  record(entry) { return invoke('approval.record', this.path, entry); }
  revoke(...args) { return invoke('approval.revoke', this.path, ...args); }
}
export class CadenceController {
  #policy;
  #failures = 0;
  constructor(policy) { this.#policy = policy; }
  get failures() { return this.#failures; }
  recordSuccess() { this.#failures = 0; }
  recordFailure() { this.#failures++; }
  nextDelay(input, rand = Math.random) { return call('nextDelay', input, this.#policy, this.#failures, rand()); }
}
