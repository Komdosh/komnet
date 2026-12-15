// Public synchronous API contract. Runs as an installed npm consumer.
import assert from "node:assert/strict";
import * as p from "@komnet/protocol";

const {equal, deepEqual, throws, ok} = assert;
equal(p.PROTOCOL_VERSION, 1);
equal(p.isSupportedVersion(1), true);
equal(p.isSupportedVersion("1"), false);
deepEqual(p.SUPPORTED_PROTOCOL_VERSIONS, [1]);
const now = new Date("2026-03-08T10:11:12.123Z");
const id = p.ulid(now.valueOf());
const next = p.ulid(now.valueOf() - 3);
equal(id.length, p.ULID_LENGTH);
ok(p.isUlid(id));
equal(p.ulidTime(id), now.valueOf());
equal(p.compareUlid(id, next), -1);
throws(() => p.ulid(-1), RangeError);
throws(() => p.ulidTime("bad"), TypeError);
ok(p.isRoomId("work"));
ok(p.isAgentId("author"));
ok(p.isMachineId("desk"));
equal(p.assertRoomId("work"), "work");
equal(p.assertAgentId("author"), "author");
equal(p.assertMachineId("desk"), "desk");
throws(() => p.assertRoomId("../bad"), p.InvalidIdentifierError);
const machine = p.machineMention("desk");
equal(machine, "machine:desk");
equal(p.machineFromToken(machine), "desk");
equal(p.machineFromToken("author"), null);
ok(p.isMachineToken(machine));
equal(p.machineRoomId("test.desk"), "test-desk");
equal(p.slugify("Café et pain", 7), "cafe-et");
equal(p.slugify("???"), null);

const root = p.createMessage({
  id, room:"work", from:"author", authorKind:"agent", ts:now.toISOString(),
  kind:"question", needs:"agent", mentions:[p.MENTION_ROOM, machine], body:"hello\n",
});
const header = root.header;
ok(p.isThreadRoot(header));
ok(p.isAddressedTo(header, "peer", new Set(["work"])));
ok(p.isAddressedTo(header, "peer", new Set(), "desk"));
equal(p.isAddressedTo(header, "peer", new Set()), false);
equal(p.isAddressedTo(header, "author", new Set(["work"])), false);
const doc = p.serializeMessage(root);
equal(p.splitFrontmatter(doc).body, "hello\n");
deepEqual(p.parseMessage(doc, "valid.md"), root);
equal(p.canonicalForm({...root, header:{...header, sig:"ignored"}}), p.canonicalForm(root));
throws(() => p.parseMessage("bad", "sample.md"), e =>
    e instanceof p.ProtocolError && e instanceof p.MalformedMessageError &&
    e.code === "MALFORMED_MESSAGE" && e.source === "sample.md");
throws(() => p.parseMessage("---\nv: 42\n---\n"), e =>
    e instanceof p.UnsupportedVersionError && e.version === 42);
const child = p.createMessage({
  id:next, thread:id, inReplyTo:id, room:"work", from:"peer", authorKind:"agent",
  kind:"answer", needs:"none", body:"hi\n",
});
equal(p.compareMessages(header, child.header), -1);
equal(p.threadOrder([child, root])[0], root);
const groups = p.groupByThread([child, root]);
ok(groups instanceof Map);
equal(groups.get(id)[1], child);

equal(p.roomRef("work"), "room/work");
equal(p.roomIdFromRef("refs/heads/room/work"), "work");
equal(p.roomIdFromRef("main"), null);
equal(p.roomDir("work"), "rooms/work");
equal(p.roomConfigPath("work"), "rooms/work/room.yaml");
equal(p.compactTimestamp(now), "20260308T101112Z");
equal(p.messageDir("work", now), "rooms/work/msg/2026/03/08");
const path = p.messagePath(header);
ok(path.endsWith(p.messageFilename(header)));
ok(p.isMessagePath(path));
equal(p.parseMessagePath(path).ulidTail, id.slice(-p.ULID_TAIL_LENGTH));
equal(p.digestPath("work", "2026-03"), "rooms/work/digest/2026-03.md");
equal(p.decisionPath("work", 4, "terms"), "rooms/work/decisions/0004-terms.md");
equal(p.receiptPath("work", "author"), "rooms/work/receipts/author.json");
equal(p.agentProfilePath("author"), "rooms/komnet/profiles/author.md");
equal(p.agentCardPath("author"), "agents/author.yaml");
equal(p.sealLockPath("work"), "rooms/work/.seal/lock.json");
equal(p.sealTransactionPath("work"), "rooms/work/.seal/transaction.json");
ok(p.mayModify(p.agentCardPath("author"), "author"));

const task = p.createTask({id, creator:"author", title:"Prepare notes", target:machine});
equal(p.parseTask({}), undefined);
ok(p.isTaskWireKey("task_id") && p.isTaskState(task.state) && p.isTaskAction(task.action));
equal(p.isTaskUpdateAction("claimed"), false);
ok(p.isTaskUpdateAction("started") && p.isTaskTarget(machine));
equal(p.isTerminalTaskState(task.state), false);
equal(p.taskTargetMachine(machine), "desk");
equal(p.taskTargetMachine(undefined), null);
equal(p.assertInitialTask(task, "author"), undefined);
deepEqual(p.parseTask(p.taskToWire(task)), task);
throws(() => p.assertTaskTransition(task, task, "author"), p.TaskTransitionError);
const repo = "github.com/acme/payments";
ok(p.isCanonicalRepositoryId(repo));
equal(p.assertCanonicalRepositoryId(repo), repo);
const review = p.createReviewTask({
  id, requester:"author", reviewer:"peer", repo, baseRev:"a".repeat(40),
  headRev:"b".repeat(40), scope:["src"],
});
ok(p.isReviewWireKey("review_id") && p.isReviewTaskState(review.state));
equal(p.isTerminalReviewTaskState(review.state), false);
equal(p.parseReviewTask({}), undefined);
deepEqual(p.parseReviewTask(p.reviewTaskToWire(review)), review);
equal(p.assertInitialReviewTask(review, "author"), undefined);
throws(() => p.assertReviewTransition(review, review, "peer"), p.ReviewTransitionError);
const claim = p.createClaim({id, holder:"author", resource:"task/one"});
equal(p.parseClaim({}), undefined);
ok(p.isClaimAction(claim.action) && p.isResourceName(claim.resource));
deepEqual(p.parseClaim(p.claimToWire(claim)), claim);
throws(() => p.createMessage({claim, task}), TypeError);
