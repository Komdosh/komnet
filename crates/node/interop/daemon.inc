import { Layout } from '@komnet/core';

const helper = (method, ...values) => unwrap(native.daemonHelper(method, JSON.stringify(values)));
const work = async (method, ...values) => unwrap(await native.daemonWork(method, JSON.stringify(values)));
export const isMethod = name => helper('isMethod', name);
export const isDaemonOnlyMethod = name => helper('isDaemonOnlyMethod', name);
export const encode = message => helper('encode', message);
export const sanitize = (...args) => helper('sanitize', ...args);
export const shouldNotify = input => helper('shouldNotify', input);
export const detectSupervisor = () => helper('detectSupervisor');
export const unitPath = kind => helper('unitPath', kind);
export const renderUnit = (...args) => helper('renderUnit', ...args);
export const installService = (...args) => work('installService', ...args);
export const uninstallService = () => work('uninstallService');
export async function isServiceInstalled() { return helper('isServiceInstalled'); }
export function createNotifier(kind, path, options = {}) {
  return {
    kind: helper('notifierKind', kind, options.webhookUrl),
    async notify(item) { await work('notify', kind, path, options.webhookUrl, item); }
  };
}
export class LineFramer {
  #framer;
  constructor(limit) { this.#framer = new native.NativeFramer(limit); }
  push(chunk) { return this.#framer.push(chunk); }
}
export class DaemonUnavailableError extends Error {
  constructor(path, cause) {
    super('no komnet daemon at ' + path, cause === undefined ? undefined : { cause });
    this.name = 'DaemonUnavailableError';
  }
}
export class DaemonRequestError extends Error {
  constructor(message, code) {
    super(message);
    this.name = 'DaemonRequestError';
    this.code = code;
  }
}
async function request(channel, method, params = {}, network, timeout) {
  const { value, error } = await channel.request(method, JSON.stringify(params), network, timeout);
  if (!error) return value;
  if (channel.mode === 'daemon') throw new DaemonRequestError(error.message, error.code);
  throw Object.assign(new Error(error.message), error);
}
export class DaemonClient {
  #channel;
  constructor(channel) { this.#channel = channel; }
  static async connect(path, timeout = 3000) {
    try { return new DaemonClient(await native.connectDaemon(path, timeout)); }
    catch (error) { throw new DaemonUnavailableError(path, error); }
  }
  static async tryConnect(path, timeout = 1500) {
    try { return await this.connect(path, timeout); }
    catch (error) { if (error instanceof DaemonUnavailableError) return null; throw error; }
  }
  static async isAlive(path, timeout = 1000) {
    const client = await this.tryConnect(path, timeout);
    if (!client) return false;
    try { await client.request('ping', {}, undefined, timeout); return true; }
    catch { return false; }
    finally { client.close(); }
  }
  async request(method, params, network, timeout) {
    if (!this.#channel) throw new Error('daemon client is closed');
    try { return await request(this.#channel, method, params, network, timeout); }
    catch (error) {
      if (!this.#channel) throw new Error('client closed');
      throw error;
    }
  }
  async identity() { return (await this.request('ping', {}, undefined, 5000)).agent ?? null; }
  async openSession(environment, network) { await this.request('sessionOpen', { environment }, network); }
  close() { this.#channel?.close(); this.#channel = undefined; }
}
export async function openBackend({ layout, client, ...options } = {}) {
  const environment = client === undefined ? undefined : { client, platform: process.platform, architecture: process.arch };
  const channel = await native.nativeBackend(JSON.stringify({ ...options, root: layout?.root, environment }));
  return {
    mode: channel.mode,
    call: (method, params, network) => request(channel, method, params, network),
    networks: async () => unwrap(await channel.networks()),
    async close() { channel.close(); },
  };
}

export class Daemon {
  #server;
  #timer;
  #log;
  #resolveClosed;
  closed = new Promise(resolve => { this.#resolveClosed = resolve; });
  constructor({ layout = new Layout(), log, ...options } = {}) {
    this.layout = layout;
    this.#log = log;
    this.#server = new native.NativeDaemon(JSON.stringify({ ...options, root: layout.root }));
  }
  get sessionLive() { return this.#server.sessionLive; }
  get agentNearby() { return this.#server.agentNearby; }
  get socketPath() { return this.layout.socketPath; }
  #drain() {
    const finished = this.#server.finished;
    for (const line of this.#server.logs()) this.#log?.(line);
    if (finished) {
      clearInterval(this.#timer);
      this.#resolveClosed();
    }
  }
  async start() {
    await this.#server.start();
    clearInterval(this.#timer);
    this.#timer = setInterval(() => this.#drain(), 100);
    this.#drain();
  }
  async stop() { clearInterval(this.#timer); await this.#server.stop(); this.#drain(); }
}

// This class drives caller-provided JavaScript objects on their host loop.
// State transitions, scheduling policy and sync all use the Rust core.
export class SyncLoop {
  #options;
  #schedule;
  #timer;
  #active;
  constructor(options) {
    this.#options = options;
    this.#schedule = new native.NativeSchedule(JSON.stringify(options.cadence ?? {}));
  }
  get state() { return this.#schedule.state; }
  get isRunning() { return this.#schedule.isRunning; }
  get lastSyncAt() { return this.#schedule.lastSyncAt; }
  start() { if (this.#schedule.start()) this.#arm(0); }
  stop() { this.#schedule.stop(); clearTimeout(this.#timer); }
  async idle() { await this.#active; }
  wake(reason) {
    if (!this.isRunning) return;
    this.#options.log?.('wake: ' + reason);
    this.#arm(0);
  }
  #arm(delay) {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => this.#tick(), delay);
    this.#timer.unref();
  }
  async #tick() {
    if (!this.isRunning || this.#active) return;
    const o = this.#options;
    this.#active = Promise.resolve().then(() => o.network.sync()).then(report => {
      this.#schedule.record(true);
      return o.onReport(report);
    }).catch(error => {
      this.#schedule.record(false);
      return o.onError(error);
    });
    try { await this.#active; } finally { this.#active = undefined; }
    if (!this.isRunning) return;
    const state = o.network.state;
    this.#arm(this.#schedule.delay(state.hasPendingHumanDecision(), o.sessionLive(),
      Math.random(), state.lastActivityAt()));
  }
}
