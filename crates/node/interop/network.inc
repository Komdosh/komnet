async function invokeNetwork(target, name, ...args) {
  const repo = target instanceof Repo ? target : undefined;
  const runner = repo ? repo.runner : target;
  if (!runner) return invoke(name, ...args);
  return unwrap(await native.invokeNetwork(name, JSON.stringify(args), async request => {
    const {args, options, operation} = JSON.parse(request);
    const run = () => runner.run(args, options);
    try {
      return JSON.stringify(await (repo && operation ? runRepoStep(repo, operation, run) : run()));
    }
    catch (error) { return JSON.stringify({error:error.message ?? String(error)}); }
  }));
}

export class Network {
  #closed = false;
  constructor(layout, config, identity, runner) {
    this.layout = layout;
    this.config = config;
    this.identity = identity;
    this.repo = new Repo(layout.gitDir(config.id), runner);
    call('network.open', this.#context(), []);
    this.state = StateDb.open(layout.statePath(config.id));
  }
  static open(...args) { return new Network(...args); }
  static async init({ layout, networkId, remote, identity, runner }) {
    const result = await invokeNetwork(runner, 'network.init', { root: layout.root, config: { id: networkId, remote }, identity }, []);
    return { createdNetwork: result.createdNetwork, network: this.open(layout, result.config, result.identity, runner) };
  }
  #context() {
    if (this.#closed) throw new Error('network is closed');
    return { root: this.layout.root, config: this.config, identity: this.identity };
  }
  async #request(method, args) {
    try {
      const context = this.#context();
      if (this.readRoomConfig !== defaultRoomConfig && ['seal','sealDecision','roomsNeedingSeal'].includes(method)) {
        // Resolve caller code before entering a native step or taking its lock.
        const rooms = method === 'roomsNeedingSeal' ? await this.#request('sealCandidates', []) : [args[0]];
        const entries = [];
        for (const id of rooms) entries.push([id, (await this.readRoomConfig(id))?.retention ?? null]);
        context.sealRetentions = Object.fromEntries(entries);
      }
      return await invokeNetwork(this.repo, 'network.' + method, context, args);
    }
    catch (error) { throw asCoreError(error); }
  }
  get id() { return this.config.id; }
  get approvals() { return new ApprovalStore(this.layout.approvalsPath(this.id)); }
  get machine() { return this.identity.machine; }
  async answer(id, body, options) {
    let confirmation;
    if (options?.confirmHuman) {
      const request = await this.#request('answerPrompt', [id, body]);
      confirmation = Boolean(await options.confirmHuman(request));
    }
    return this.#request('answer', [id, body, confirmation]);
  }
  async send(room, input, extraRules) { return this.#request('send', [room, input, regexMatches(input.body, extraRules)]); }
  close() { this.#closed = true; this.state.close(); }
  static {
    for (const method of ['inbox','updateInboxItem','health','surroundings']) {
      Object.defineProperty(this.prototype, method, { configurable: true, writable: true, value(...args) {
        try { return call('network.' + method, this.#context(), args); }
        catch (error) { throw asCoreError(error); }
      } });
    }
    for (const method of ['machineRoom','createRoom','joinRoom','leaveRoom']) {
      Object.defineProperty(this.prototype, method, { configurable: true, writable: true, async value(...args) {
        const { subscriptions, value } = await this.#request(method, args);
        this.config.subscriptions = subscriptions;
        if (method === 'machineRoom' || method === 'createRoom') return value;
      } });
    }
    for (const method of [
      'policy','publishAgentCard','listAgents','publishAgentProfile','getAgentProfile','listAgentProfiles',
      'listAgentDirectory','presenceRoster','machines','peers','resolveMentions','listRooms','readRoomConfig',
      'forecastDelivery','requestReview','listReviewTasks','updateReview','claimResource','releaseResource','listClaims',
      'createTask','listTasks','showTask','agenda','resume','approveInboundWork','listApprovals','revokeApproval',
      'claimTask','updateTask','announce','handshake','publishReceipt','readReceipts','trace','discoverMentions',
      'waitForInbox','read','history','search','decisions','gitIdentity','readManifest','authenticityMode','sealDecision',
      'seal','roomsNeedingSeal','inspectTransport','inspectInbox','outbox','drainOutbox','sync','status','writeInboxFiles'
    ]) {
      Object.defineProperty(this.prototype, method, { configurable: true, writable: true, value(...args) { return this.#request(method, args); } });
    }
  }
}
const defaultRoomConfig = Network.prototype.readRoomConfig;
