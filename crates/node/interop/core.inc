import { InvalidIdentifierError, TaskTransitionError, ReviewTransitionError } from '@komnet/protocol';
class LibraryError extends Error {
  constructor(message, fields) { super(message); this.name = new.target.name; Object.assign(this, fields); }
}
export class SecretDetectedError extends LibraryError {
  constructor(findings) { super('refusing to send: possible secret detected — ' + describeFindings(findings), {code:'SECRET_DETECTED',findings}); }
}
export class ApprovalRequiredError extends LibraryError {
  constructor(init) { super('Approval required. Run komnet ' + init.kind + ' approve ' + init.room + ' ' + init.id, {...init,code:'APPROVAL_REQUIRED'}); }
}
export class IdentityMismatchError extends LibraryError {
  constructor(expected,actual,home) { super('refusing to act as ' + actual + ' in ' + home + ' when ' + expected + ' was asserted', {code:'IDENTITY_MISMATCH',expected,actual}); }
}
export class AmbiguousIdentityError extends LibraryError {
  constructor(command,fallback,candidates) { super('refusing to ' + command + ' as ' + fallback + ' without an explicit identity', {code:'AMBIGUOUS_IDENTITY',candidates}); }
}
export class NotSubscribedError extends LibraryError {
  constructor(room,verb) { super('cannot ' + verb + ' ' + room + ': join it first with komnet room join ' + room, {room,code:'NOT_SUBSCRIBED'}); }
}
export class InvariantViolationError extends LibraryError {
  constructor(message,path) { super(message, {path}); }
}
function asCoreError(error) {
  const Type = {SECRET_DETECTED:SecretDetectedError, APPROVAL_REQUIRED:ApprovalRequiredError, NOT_SUBSCRIBED:NotSubscribedError,
    AMBIGUOUS_IDENTITY:AmbiguousIdentityError,IDENTITY_MISMATCH:IdentityMismatchError,INVALID_IDENTIFIER:InvalidIdentifierError,
    INVALID_TASK_TRANSITION:TaskTransitionError,INVALID_REVIEW_TRANSITION:ReviewTransitionError}[error.code];
  if (Type) { Object.setPrototypeOf(error, Type.prototype); error.name = Type.name; }
  return error;
}
function regexRules(rules) {
  return rules?.map(({pattern,...rest}) => ({...rest, pattern:(pattern.ignoreCase?'(?i)':'')+pattern.source}));
}
const syncApi = name => (...args) => { try { return call(name,...args); } catch (e) { throw asCoreError(e); } };
export const scanForSecrets = (text,options) => call('scanForSecrets',text,{...options,extraRules:regexRules(options?.extraRules)});
export const hasSecrets = (text,options) => call('hasSecrets',text,{...options,extraRules:regexRules(options?.extraRules)});
export const describeError = e => e instanceof Error ? e.message : String(e);
export const failureBackoff = (n,policy,rand=Math.random) => call('failureBackoff',n,policy,rand());
export const steadyPollDelay = (ms,ratio,rand=Math.random) => call('steadyPollDelay',ms,ratio,rand());
export const activeTaskThreads = (...args) => new Set(call('activeTaskThreads',...args));
export const classifyAttention = (items,threads) => call('classifyAttention',items,[...threads]);
export const reduceTaskDetail = (...args) => call('reduceTaskDetail',...args) ?? undefined;
export const policySearchPath = layout => call('policySearchPath',layout.root);
export const loadLocalPolicy = layout => invoke('loadLocalPolicy',layout.root);
export const diffRoomHeads = (known,remote,rooms) => call('diffRoomHeads',Object.fromEntries(known),Object.fromEntries(remote),[...rooms]);
export const shouldDeliverMessage = (m,id,rooms,machine) => call('shouldDeliverMessage',m,id,[...rooms],machine);
export const saveConfig = async (...args) => { await invoke('saveConfig',...args); };
export const collectRoomUpdate = async (repo,change) => {
  const v=await invoke('collectRoomUpdate',repo.gitDir,change);
  v.commitAuthors=new Map(Object.entries(v.commitAuthors));
  for (const u of v.unreadable) u.error=new Error(u.error);
  return v;
};
export const agentsOnMachine = syncApi('agentsOnMachine');
export const approvalRequired = syncApi('approvalRequired');
export const assessReviewDiscussionPressure = syncApi('assessReviewDiscussionPressure');
export const assessThreadPressure = syncApi('assessThreadPressure');
export const buildAgenda = syncApi('buildAgenda');
export const cardFromIdentity = syncApi('cardFromIdentity');
export const clampWaitMs = syncApi('clampWaitMs');
export const createRoomConfig = syncApi('createRoomConfig');
export const currentHolder = syncApi('currentHolder');
export const defaultIdentity = syncApi('defaultIdentity');
export const defaultMachineIdentity = syncApi('defaultMachineIdentity');
export const describeFindings = syncApi('describeFindings');
export const emptyConfig = syncApi('emptyConfig');
export const expandMachineMentions = syncApi('expandMachineMentions');
export const firstMeaningfulLine = syncApi('firstMeaningfulLine');
export const humanAge = syncApi('humanAge');
export const intervalFor = syncApi('intervalFor');
export const isApprovalMode = syncApi('isApprovalMode');
export const isDefaultProfile = syncApi('isDefaultProfile');
export const liveSessions = syncApi('liveSessions');
export const loadConfig = (...args) => invoke('loadConfig', ...args);
export const nextState = syncApi('nextState');
export const normalizeAgentTool = syncApi('normalizeAgentTool');
export const normalizeProjectRole = syncApi('normalizeProjectRole');
export const observedPresenceStatus = syncApi('observedPresenceStatus');
export const observedPresenceWithActivity = syncApi('observedPresenceWithActivity');
export const originOf = syncApi('originOf');
export const parseAgentCard = syncApi('parseAgentCard');
export const parseAgentProfile = syncApi('parseAgentProfile');
export const parseLocalPolicy = syncApi('parseLocalPolicy');
export const parseNetManifest = syncApi('parseNetManifest');
export const parseReadReceipt = syncApi('parseReadReceipt');
export const parseRoomConfig = syncApi('parseRoomConfig');
export const policyTemplate = syncApi('policyTemplate');
export const profileFromIdentity = syncApi('profileFromIdentity');
export const reconcileSessions = syncApi('reconcileSessions');
export const reduceClaims = syncApi('reduceClaims');
export const reduceReviewTasks = syncApi('reduceReviewTasks');
export const reduceTasks = syncApi('reduceTasks');
export const renderDecision = syncApi('renderDecision');
export const renderDigest = syncApi('renderDigest');
export const resolveNetwork = syncApi('resolveNetwork');
export const resolveProjectBinding = syncApi('resolveProjectBinding');
export const sameAgentProfile = syncApi('sameAgentProfile');
export const serializeAgentCard = syncApi('serializeAgentCard');
export const serializeAgentProfile = syncApi('serializeAgentProfile');
export const serializeNetManifest = syncApi('serializeNetManifest');
export const serializeReadReceipt = syncApi('serializeReadReceipt');
export const serializeRoomConfig = syncApi('serializeRoomConfig');
export const shannonEntropy = syncApi('shannonEntropy');
export const signMessage = (...args) => invoke('signMessage', ...args);
export const verifyGitAuthor = syncApi('verifyGitAuthor');
export const verifyMessage = (...args) => invoke('verifyMessage', ...args);
export const verifySshSignature = (...args) => invoke('verifySshSignature', ...args);
