// Preserve the public error classes, including instanceof across native calls.
export class ProtocolError extends Error {
  constructor(code, message, options) {
    super(message, options);
    this.name = new.target.name;
    this.code = code;
  }
}
export class MalformedMessageError extends ProtocolError {
  constructor(message, source, options) {
    super("MALFORMED_MESSAGE", message, options);
    this.source = source;
  }
}
export class UnsupportedVersionError extends ProtocolError {
  constructor(version) {
    super("UNSUPPORTED_VERSION", `message declares protocol version ${version}, which this build cannot read; upgrade komnet`);
    this.version = version;
  }
}
export class InvalidIdentifierError extends ProtocolError {
  constructor(kind, value, rule) {
    super("INVALID_IDENTIFIER", `invalid ${kind} ${JSON.stringify(value)}: must match ${rule}`);
  }
}
export class ReviewTransitionError extends ProtocolError {
  constructor(message) { super("INVALID_REVIEW_TRANSITION", message); }
}
export class TaskTransitionError extends ProtocolError {
  constructor(message) { super("INVALID_TASK_TRANSITION", message); }
}

const protocolErrors = {
  MALFORMED_MESSAGE: MalformedMessageError,
  UNSUPPORTED_VERSION: UnsupportedVersionError,
  INVALID_IDENTIFIER: InvalidIdentifierError,
  INVALID_REVIEW_TRANSITION: ReviewTransitionError,
  INVALID_TASK_TRANSITION: TaskTransitionError,
};

function protocolCall(name, ...args) {
  try {
    return call(name, ...args);
  } catch (error) {
    const Class = protocolErrors[error.code] ?? (name === "ulid" ? RangeError : TypeError);
    Object.setPrototypeOf(error, Class.prototype);
    error.name = Class.name;
    throw error;
  }
}

// Keep JS-only values at the boundary. All ordering and routing rules run in Rust.
export function isAddressedTo(header, agent, rooms, machine) {
  return protocolCall("isAddressedTo", header, agent, Array.from(rooms), machine);
}
export function messageDir(room, date) {
  return protocolCall("messageDir", room, date.toISOString());
}
export function compactTimestamp(date) {
  return protocolCall("compactTimestamp", date.toISOString());
}
function headerKeys({header: {id, thread, inReplyTo}}) {
  return {id, thread, inReplyTo};
}
export function threadOrder(messages) {
  return protocolCall("threadOrder", messages.map(headerKeys)).map(i => messages[i]);
}
export function groupByThread(messages) {
  const groups = protocolCall("groupByThread", messages.map(headerKeys));
  return new Map(groups.map(([id, indices]) => [id, indices.map(i => messages[i])]));
}

export const isSupportedVersion = (...args) => protocolCall("isSupportedVersion", ...args);
export const createReviewTask = (...args) => protocolCall("createReviewTask", ...args);
export const parseReviewTask = (...args) => protocolCall("parseReviewTask", ...args) ?? undefined;
export const reviewTaskToWire = (...args) => protocolCall("reviewTaskToWire", ...args);
export const isReviewWireKey = (...args) => protocolCall("isReviewWireKey", ...args);
export const isReviewTaskState = (...args) => protocolCall("isReviewTaskState", ...args);
export const isCanonicalRepositoryId = (...args) => protocolCall("isCanonicalRepositoryId", ...args);
export const isTerminalReviewTaskState = (...args) => protocolCall("isTerminalReviewTaskState", ...args);
export const assertCanonicalRepositoryId = (...args) => protocolCall("assertCanonicalRepositoryId", ...args);
export const assertInitialReviewTask = (...args) => void protocolCall("assertInitialReviewTask", ...args);
export const assertReviewTransition = (...args) => void protocolCall("assertReviewTransition", ...args);
export const createTask = (...args) => protocolCall("createTask", ...args);
export const parseTask = (...args) => protocolCall("parseTask", ...args) ?? undefined;
export const taskToWire = (...args) => protocolCall("taskToWire", ...args);
export const isTaskWireKey = (...args) => protocolCall("isTaskWireKey", ...args);
export const isTaskState = (...args) => protocolCall("isTaskState", ...args);
export const isTaskAction = (...args) => protocolCall("isTaskAction", ...args);
export const isTaskUpdateAction = (...args) => protocolCall("isTaskUpdateAction", ...args);
export const isTaskTarget = (...args) => protocolCall("isTaskTarget", ...args);
export const isTerminalTaskState = (...args) => protocolCall("isTerminalTaskState", ...args);
export const taskTargetMachine = (...args) => protocolCall("taskTargetMachine", ...args);
export const assertInitialTask = (...args) => void protocolCall("assertInitialTask", ...args);
export const assertTaskTransition = (...args) => void protocolCall("assertTaskTransition", ...args);
export function ulid(now = Date.now()) { return protocolCall("ulid", now); }
export const isUlid = (...args) => protocolCall("isUlid", ...args);
export const ulidTime = (...args) => protocolCall("ulidTime", ...args);
export const compareUlid = (...args) => protocolCall("compareUlid", ...args);
export const isRoomId = (...args) => protocolCall("isRoomId", ...args);
export const isAgentId = (...args) => protocolCall("isAgentId", ...args);
export const isMachineId = (...args) => protocolCall("isMachineId", ...args);
export const isMachineToken = (...args) => protocolCall("isMachineToken", ...args);
export const assertRoomId = (...args) => protocolCall("assertRoomId", ...args);
export const assertAgentId = (...args) => protocolCall("assertAgentId", ...args);
export const assertMachineId = (...args) => protocolCall("assertMachineId", ...args);
export const machineMention = (...args) => protocolCall("machineMention", ...args);
export const machineFromToken = (...args) => protocolCall("machineFromToken", ...args);
export const machineRoomId = (...args) => protocolCall("machineRoomId", ...args);
export const slugify = (...args) => protocolCall("slugify", ...args);
export const splitFrontmatter = (...args) => protocolCall("splitFrontmatter", ...args);
export const parseMessage = (...args) => protocolCall("parseMessage", ...args);
export const serializeMessage = (...args) => protocolCall("serializeMessage", ...args);
export const canonicalForm = (...args) => protocolCall("canonicalForm", ...args);
export const createMessage = (...args) => protocolCall("createMessage", ...args);
export const isThreadRoot = (...args) => protocolCall("isThreadRoot", ...args);
export const roomRef = (...args) => protocolCall("roomRef", ...args);
export const roomIdFromRef = (...args) => protocolCall("roomIdFromRef", ...args);
export const roomDir = (...args) => protocolCall("roomDir", ...args);
export const roomConfigPath = (...args) => protocolCall("roomConfigPath", ...args);
export const messagePath = (...args) => protocolCall("messagePath", ...args);
export const messageFilename = (...args) => protocolCall("messageFilename", ...args);
export const parseMessagePath = (...args) => protocolCall("parseMessagePath", ...args);
export const isMessagePath = (...args) => protocolCall("isMessagePath", ...args);
export const digestPath = (...args) => protocolCall("digestPath", ...args);
export const decisionPath = (...args) => protocolCall("decisionPath", ...args);
export const receiptPath = (...args) => protocolCall("receiptPath", ...args);
export const agentCardPath = (...args) => protocolCall("agentCardPath", ...args);
export const agentProfilePath = (...args) => protocolCall("agentProfilePath", ...args);
export const sealLockPath = (...args) => protocolCall("sealLockPath", ...args);
export const sealTransactionPath = (...args) => protocolCall("sealTransactionPath", ...args);
export const mayModify = (...args) => protocolCall("mayModify", ...args);
export const compareMessages = (...args) => protocolCall("compareMessages", ...args);
export const claimToWire = (...args) => protocolCall("claimToWire", ...args);
export const createClaim = (...args) => protocolCall("createClaim", ...args);
export const isClaimAction = (...args) => protocolCall("isClaimAction", ...args);
export const isResourceName = (...args) => protocolCall("isResourceName", ...args);
export const parseClaim = (...args) => protocolCall("parseClaim", ...args) ?? undefined;
