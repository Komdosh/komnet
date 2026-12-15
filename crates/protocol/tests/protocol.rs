//! Direct successors of packages/protocol/test/protocol.test.ts from v2.0.0.
use komnet_protocol::*;
use serde_json::{Value, json};
use std::cmp::Ordering;

const ID: &str = "01J8XR7K9MQ4Z2N8P0VWXYZABC";
const PEER: &str = "alice-cursor";
const AUTHOR: &str = "writer";
const ROOM: &str = "architecture";
const TS: &str = "2026-08-11T14:22:33.412Z";

fn with(mut value: Value, fields: Value) -> Value {
    value
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    value
}
fn message(fields: Value) -> Value {
    let base = json!({
        "id":ID,"room":ROOM,"from":AUTHOR,"authorKind":"agent","kind":"question","needs":"human",
        "ts":TS,"body":"Are refunds partial-capable?\n",
    });
    create_message(&with(base, fields)).unwrap()
}
fn sample() -> Value {
    message(json!({}))
}
fn encoded() -> String {
    serialize_message(&sample()).unwrap()
}

fn review() -> Value {
    create_review_task(&json!({
        "id":"01J8XR7K9MQ4Z2N8P0VWXYZABD","requester":AUTHOR,"reviewer":PEER,
        "repo":"github.com/acme/payments","baseRev":"1".repeat(40),"headRev":"2".repeat(40),
        "scope":["src/refunds"],"deadline":"2026-08-12T12:00:00.000Z",
    }))
    .unwrap()
}
fn task() -> Value {
    create_task(
        &json!({"id":"01J8XR7K9MQ4Z2N8P0VWXYZABG","creator":AUTHOR,"title":"Ship task messages",
        "target":PEER,"staleAfterSeconds":3600}),
    )
    .unwrap()
}
fn rejects(result: anyhow::Result<impl Sized>, code: &str) {
    let Err(err) = result else {
        panic!("expected {code}")
    };
    assert_eq!(err.downcast_ref::<ProtocolError>().unwrap().code, code);
}

#[test]
fn k414_mint_roundtrip() {
    let mut ids = UlidGenerator::default();
    for ms in [0, 1786458153000, MAX_ULID_TIME] {
        let id = ids.mint(ms).unwrap();
        assert_eq!(id.len(), 26);
        assert!(is_ulid(&id));
        assert_eq!(ulid_time(&id).unwrap(), ms);
    }
    assert!(ids.mint(MAX_ULID_TIME + 1).is_err());
    assert!(ulid_time("short").is_err());
}
#[test]
fn k415_sort_by_string() {
    let mut ids = UlidGenerator::default();
    let seq = [1000, 2000, 3000].map(|n| ids.mint(n).unwrap());
    assert!(seq.windows(2).all(|pair| pair[0] < pair[1]));
}
#[test]
fn k416_same_millisecond_monotonic() {
    let mut ids = UlidGenerator::default();
    let seq: Vec<_> = (0..200).map(|_| ids.mint(5000).unwrap()).collect();
    assert!(seq.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(seq.iter().all(|id| ulid_time(id).unwrap() == 5000));
}
#[test]
fn k417_backwards_clock() {
    let mut ids = UlidGenerator::default();
    let first = ids.mint(9000).unwrap();
    let second = ids.mint(8000).unwrap();
    assert!(second > first);
    assert_eq!(ulid_time(&second).unwrap(), 9000)
}
#[test]
fn k418_crockford() {
    for _ in 0..50 {
        assert!(!ulid().contains(['I', 'L', 'O', 'U']));
    }
    for c in ["I", "L", "O", "U"] {
        assert!(!is_ulid(&c.repeat(26)))
    }
}
#[test]
fn k419_valid_and_unsafe_ids() {
    for name in ["architecture", "checkout-refunds", "x", &"a".repeat(63)] {
        assert!(valid_room(name));
    }
    for name in [
        "Architecture",
        "-leading",
        "trailing-",
        "has/slash",
        "main",
        "head",
        "refs",
        "master",
        "komnet",
        "é",
        "",
        &"a".repeat(64),
    ] {
        assert!(!valid_room(name));
        rejects(room_ref(name), "INVALID_IDENTIFIER");
    }
    assert!(valid_agent("a.b_c"));
    assert!(valid_agent(&"a".repeat(40)));
    for name in ["../other", "a/b", "a\n", ".a", "a_", &"a".repeat(41)] {
        assert!(!valid_agent(name));
        rejects(agent_card_path(name), "INVALID_IDENTIFIER");
    }
}
#[test]
fn k420_slugify() {
    for (input, expected) in [
        ("API Design", "api-design"),
        ("  Checkout / Refunds  ", "checkout-refunds"),
        ("Mêlée", "melee"),
    ] {
        assert_eq!(slugify(input, 63).as_deref(), Some(expected));
    }
    assert_eq!(slugify("abc def", 4).as_deref(), Some("abc"));
    assert_eq!(slugify("!!!", 63), None)
}
#[test]
fn k421_profile_path() {
    assert_eq!(
        agent_profile_path(AUTHOR).unwrap(),
        "rooms/komnet/profiles/writer.md"
    );
    assert!(room_dir("komnet").is_err())
}
#[test]
fn k422_profile_ownership() {
    assert!(may_modify(&agent_profile_path(AUTHOR).unwrap(), AUTHOR));
    assert!(!may_modify(&agent_profile_path(PEER).unwrap(), AUTHOR));
}
#[test]
fn k423_message_roundtrip() {
    assert_eq!(parse_message(&encoded()).unwrap(), sample());
}
#[test]
fn k424_byte_stability() {
    let first = encoded();
    assert_eq!(
        serialize_message(&parse_message(&first).unwrap()).unwrap(),
        first
    );
}
#[test]
fn k425_unknown_fields() {
    let raw=encoded().replace("needs: human","needs: human\nfuture_field: from-a-newer-peer\nadditional: [null, 1, {nested: true}]\nblank: null");
    let parsed = parse_message(&raw).unwrap();
    assert_eq!(
        parsed["header"]["extra"],
        json!({"future_field":"from-a-newer-peer","additional":[null,1,{"nested":true}],"blank":null})
    );
    let second = serialize_message(&parsed).unwrap();
    assert!(second.contains("future_field: from-a-newer-peer"));
    assert_eq!(parse_message(&second).unwrap(), parsed)
}
#[test]
fn k426_unknown_version() {
    let err = parse_message(&encoded().replace("v: 1", "v: 99")).unwrap_err();
    let error = err.downcast_ref::<ProtocolError>().unwrap();
    assert_eq!(error.code, "UNSUPPORTED_VERSION");
    assert_eq!(error.version, Some(99));
    assert!(error.message.contains("upgrade komnet"));
}
#[test]
fn k427_reject_malformed() {
    for raw in [
        "no frontmatter",
        "---\nv: 1\nunterminated",
        "---\n---\n",
        "---\n[abc]\n---\n",
        "---\n{\n---\n",
    ] {
        rejects(parse_message(raw), "MALFORMED_MESSAGE")
    }
    for (from, to) in [
        ("needs: human", "needs: maybe"),
        ("room: architecture", "room: MAIN"),
        ("v: 1", "v: 1\nv: 1"),
        ("v: 1", "v: wrong"),
        ("kind: question", "kind: nope"),
        ("from: writer", "from: ../unsafe"),
        (TS, "not-a-date"),
        (ID, "not-a-ulid"),
        ("needs: human", "needs: human\nmentions: [true]"),
    ] {
        let input = encoded().replace(from, to);
        let err = parse_message_at(&input, "file.md").unwrap_err();
        let err = err.downcast_ref::<ProtocolError>().unwrap();
        assert_eq!(err.code, "MALFORMED_MESSAGE");
        assert_eq!(err.source.as_deref(), Some("file.md"));
    }
}
#[test]
fn k428_crlf() {
    assert_eq!(
        parse_message(&encoded().replace('\n', "\r\n")).unwrap(),
        sample()
    );
}
#[test]
fn k429_exclude_signature() {
    let mut m = sample();
    let unsigned = canonical_form(&m).unwrap();
    m["header"]["sig"] = json!("SIGNATURE");
    assert!(serialize_message(&m).unwrap().contains("SIGNATURE"));
    assert_eq!(canonical_form(&m).unwrap(), unsigned);
    assert!(unsigned.contains("Are refunds partial-capable?"));
}
#[test]
fn k430_review_roundtrip() {
    let m = message(json!({"needs":"agent","mentions":[PEER],"review":review()}));
    let raw = serialize_message(&m).unwrap();
    assert!(raw.contains("review_state: requested"));
    assert!(raw.contains("review_repo: github.com/acme/payments"));
    assert_eq!(parse_message(&raw).unwrap(), m);
}
#[test]
fn k431_reject_invalid_review() {
    let raw = serialize_message(&message(json!({"needs":"agent","review":review()}))).unwrap();
    for (from, to) in [
        ("review_head_rev: ", "removed: "),
        ("review_state: requested", "review_state: maybe"),
        ("src/refunds", "../outside"),
        ("github.com/acme/payments", "/home/payments"),
        ("2026-08-12T12:00:00.000Z", "tomorrow"),
    ] {
        rejects(parse_message(&raw.replace(from, to)), "MALFORMED_MESSAGE");
    }
}
#[test]
fn k432_task_roundtrip() {
    let m = message(json!({"needs":"agent","mentions":[PEER],"task":task()}));
    let raw = serialize_message(&m).unwrap();
    for line in ["v: 1", "task_state: open", "task_target: alice-cursor"] {
        assert!(raw.lines().any(|l| l == line))
    }
    assert_eq!(parse_message(&raw).unwrap(), m);
}
#[test]
fn k433_reject_invalid_snapshot() {
    let raw = serialize_message(&message(json!({"needs":"agent","task":task()}))).unwrap();
    for (from, to) in [
        ("task_creator: writer", "removed: writer"),
        ("task_state: open", "task_state: claimed"),
        (
            "task_state: open",
            "task_state: open\ntask_assignee: writer",
        ),
        (
            "task_stale_after_seconds: 3600",
            "task_stale_after_seconds: 59",
        ),
    ] {
        rejects(parse_message(&raw.replace(from, to)), "MALFORMED_MESSAGE");
    }
}
#[test]
fn k434_review_lifecycle() {
    let mut v = review();
    assert_initial_review_task(&v, AUTHOR).unwrap();
    for (state, actor) in [
        ("reviewing", PEER),
        ("reported", PEER),
        ("discussing", AUTHOR),
        ("discussing", PEER),
        ("completed", AUTHOR),
    ] {
        let next = with(v.clone(), json!({"state":state}));
        assert_review_transition(&v, &next, actor).unwrap();
        v = next;
    }
    assert!(is_terminal_review_task_state(v["state"].as_str().unwrap()));
}
#[test]
fn k435_review_authority() {
    let reviewing = with(review(), json!({"state":"reviewing"}));
    let discussing = with(review(), json!({"state":"discussing"}));
    let done = with(review(), json!({"state":"completed"}));
    let changed = with(reviewing.clone(), json!({"headRev":"3".repeat(40)}));
    for (a, b, actor) in [
        (&review(), &reviewing, AUTHOR),
        (&review(), &changed, PEER),
        (&discussing, &done, PEER),
        (&done, &discussing, AUTHOR),
    ] {
        rejects(
            assert_review_transition(a, b, actor),
            "INVALID_REVIEW_TRANSITION",
        )
    }
}
#[test]
fn k436_task_lifecycle() {
    let mut v = task();
    assert_initial_task(&v, AUTHOR).unwrap();
    let refined = with(
        v.clone(),
        json!({"action":"refined","title":"Implement task protocol"}),
    );
    assert_task_transition(&v, &refined, "bob").unwrap();
    v = refined;
    for (action, state) in [
        ("claimed", "claimed"),
        ("started", "in_progress"),
        ("blocked", "blocked"),
        ("stuck", "stuck"),
        ("started", "in_progress"),
        ("completed", "completed"),
    ] {
        let next = with(
            v.clone(),
            json!({"action":action,"state":state,"assignee":PEER}),
        );
        assert_task_transition(&v, &next, PEER).unwrap();
        v = next;
    }
    assert!(is_terminal_task_state(v["state"].as_str().unwrap()));
}
#[test]
fn k437_task_authority() {
    let open = task();
    let claimed = with(
        task(),
        json!({"action":"claimed","state":"claimed","assignee":PEER}),
    );
    let stolen = with(claimed.clone(), json!({"assignee":"bob"}));
    let skipped = with(
        claimed.clone(),
        json!({"action":"completed","state":"completed"}),
    );
    let cancelled = with(task(), json!({"action":"cancelled","state":"cancelled"}));
    for (a, b, actor) in [
        (&open, &stolen, "bob"),
        (&claimed, &skipped, PEER),
        (&open, &cancelled, "bob"),
    ] {
        rejects(
            assert_task_transition(a, b, actor),
            "INVALID_TASK_TRANSITION",
        )
    }
}

#[test]
fn k438_message_path() {
    let m = sample();
    assert_eq!(
        message_filename(&m["header"]).unwrap(),
        "20260811T142233Z-writer-P0VWXYZABC.md"
    );
    assert_eq!(
        message_path(&m["header"]).unwrap(),
        "rooms/architecture/msg/2026/08/11/20260811T142233Z-writer-P0VWXYZABC.md"
    )
}
#[test]
fn k439_parse_message_path() {
    let path = message_path(&sample()["header"]).unwrap();
    let parsed = parse_message_path(&path).unwrap();
    assert_eq!(
        parsed,
        json!({"room":ROOM,"agentId":AUTHOR,"year":"2026","month":"08","day":"11","timestamp":"20260811T142233Z","ulidTail":"P0VWXYZABC"})
    );
    assert!(is_message_path(&path));
    assert!(parse_message_path("rooms/architecture/room.yaml").is_none());
}
#[test]
fn k440_room_refs() {
    assert_eq!(room_ref(ROOM).unwrap(), "room/architecture");
    assert_eq!(room_id_from_ref("refs/heads/room/architecture"), Some(ROOM));
    assert_eq!(room_id_from_ref("room/architecture"), Some(ROOM));
    assert_eq!(room_id_from_ref("refs/heads/main"), None);
}
#[test]
fn k441_decisions() {
    assert_eq!(
        decision_path(ROOM, 7, "event-envelope").unwrap(),
        "rooms/architecture/decisions/0007-event-envelope.md"
    );
    assert!(decision_path(ROOM, 0, "x").is_err());
    assert!(decision_path(ROOM, 1, "../../x").is_err());
}
#[test]
fn k442_seal_paths() {
    let id = Some("0123456789abcdef");
    assert_eq!(
        digest_path(ROOM, "2026-08", id).unwrap(),
        "rooms/architecture/digest/2026-08-0123456789abcdef.md"
    );
    assert_eq!(
        seal_transaction_path(ROOM).unwrap(),
        "rooms/architecture/.seal/transaction.json"
    );
    assert!(digest_path(ROOM, "2026-8", id).is_err());
    assert!(digest_path(ROOM, "2026-08", Some("not-a-seal-id")).is_err());
}
#[test]
fn k443_append_only() {
    for path in [
        agent_card_path(AUTHOR).unwrap(),
        receipt_path(ROOM, AUTHOR).unwrap(),
    ] {
        assert!(may_modify(&path, AUTHOR))
    }
    for path in [
        agent_card_path(PEER).unwrap(),
        receipt_path(ROOM, PEER).unwrap(),
        message_path(&sample()["header"]).unwrap(),
    ] {
        assert!(!may_modify(&path, AUTHOR))
    }
}
#[test]
fn k444_direct_mentions() {
    let m = message(json!({"mentions":[PEER]}));
    assert!(is_addressed_to(&m["header"], PEER, true, None));
    assert!(!is_addressed_to(&m["header"], "bob", true, None));
}
#[test]
fn k445_room_mentions() {
    let m = message(json!({"mentions":["@room"]}));
    assert!(is_addressed_to(&m["header"], PEER, true, None));
    assert!(!is_addressed_to(&m["header"], PEER, false, None));
}
#[test]
fn k446_self_routing() {
    let m = message(json!({"mentions":["@room",AUTHOR,"machine:desk"]}));
    assert!(!is_addressed_to(&m["header"], AUTHOR, true, Some("desk")));
}

fn replies() -> [Value; 3] {
    let root = message(json!({"id":ulid()}));
    let a = message(
        json!({"id":ulid(),"thread":root["header"]["id"],"inReplyTo":root["header"]["id"],"body":"first"}),
    );
    let b = message(
        json!({"id":ulid(),"thread":root["header"]["id"],"inReplyTo":root["header"]["id"],"body":"second"}),
    );
    [root, a, b]
}

#[test]
fn k447_ancestry() {
    let [root, a, b] = replies();
    assert_eq!(
        thread_order(&[b.clone(), root.clone(), a.clone()]),
        vec![root, a, b]
    );
}
#[test]
fn k448_orphan() {
    let [_, a, _] = replies();
    assert_eq!(thread_order(std::slice::from_ref(&a)), vec![a]);
}
#[test]
fn k449_deep_thread() {
    let mut chain = vec![sample()];
    for i in 0..20000 {
        let parent = &chain.last().unwrap()["header"]["id"];
        chain.push(message(
            json!({"id":ulid(),"thread":ID,"inReplyTo":parent,"body":format!("d{i}")}),
        ))
    }
    chain.reverse();
    let ordered = thread_order(&chain);
    assert_eq!(ordered.len(), 20001);
    assert_eq!(ordered.first().unwrap()["header"]["id"], ID);
    assert_eq!(ordered.last().unwrap()["body"], "d19999");
}
#[test]
fn k450_thread_groups() {
    let [root, a, _] = replies();
    let id = root["header"]["id"].as_str().unwrap().to_owned();
    let groups = group_by_thread(&[a.clone(), root.clone(), sample()]);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[&id], json!([root, a]));
}
#[test]
fn k451_ulid_over_clock() {
    let early = message(json!({"id":ulid(),"ts":"2030-01-01T00:00:00.000Z"}));
    let late = message(json!({"id":ulid(),"ts":"2020-01-01T00:00:00.000Z"}));
    assert_eq!(
        compare_messages(&early["header"], &late["header"]),
        Ordering::Less
    );
}
