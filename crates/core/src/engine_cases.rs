use super::*;
fn diff(known: &V, remote: &V) -> V {
    diff_room_heads(
        &serde_json::from_value(known.clone()).unwrap(),
        &serde_json::from_value(remote.clone()).unwrap(),
        &["arch".to_owned(), "checkout".to_owned()].into(),
    )
}
fn policy_at(yaml: &str) -> Result<V> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("policy.yaml"), yaml)?;
    Ok(policy::local(dir.path(), false)?["policy"].take())
}
fn check(mode: &str, requester: &str, listed: bool) -> bool {
    let d = tempfile::tempdir().unwrap();
    let n = Network::new(d.path(), "team".into(), json!({"agent":{"id":"alice"}})).unwrap();
    fs::write(
        d.path().join("policy.yaml"),
        format!(
            "approvals:\n  inboundWork: {mode}\n  localAgents: {}\n",
            if listed { "[bob]" } else { "[]" }
        ),
    )
    .unwrap();
    n.require_approval("task", "work", &wire::ulid(), requester)
        .is_ok()
}
#[test]
fn schema_preserves_wal_metadata_and_completion() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("state.db");
    let db = State::open(&path).unwrap();
    db.set("seenRooms", "{}").unwrap();
    let m =
        json!({"header":{"room":"work","id":"id","tags":["ops"],"needs":"agent"},"body":"hello"});
    assert!(db.add(&m, "path").unwrap());
    assert!(!db.add(&m, "path").unwrap());
    let reader = State::open(&path).unwrap();
    assert_eq!(
        reader
            .0
            .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    assert_eq!(reader.pending(None).unwrap(), 1);
    assert!(db.complete("id", false, false).unwrap());
    assert_eq!(reader.pending(None).unwrap(), 0);
    drop(reader);
    drop(db);
    let db = State::open(&path).unwrap();
    assert_eq!(db.inbox(&json!({"processedOnly":true})).unwrap().len(), 1);
    assert_eq!(db.get("seenRooms").unwrap().unwrap(), "{}");
    db.set("schemaVersion", "2").unwrap();
    drop(db);
    let rebuilt = State::open(&path).unwrap();
    assert_eq!(rebuilt.get("schemaVersion").unwrap().unwrap(), "3");
    assert!(
        rebuilt
            .inbox(&json!({"includeProcessed":true}))
            .unwrap()
            .is_empty()
    );
    assert_eq!(rebuilt.get("seenRooms").unwrap().unwrap(), "{}");
}

#[test]
fn k162_head_diff() {
    let d = diff(
        &json!({"arch":"a"}),
        &json!({"arch":"a","checkout":"b","misc":"c"}),
    );
    assert_eq!(
        d["changed"],
        json!([{"roomId":"checkout","from":null,"to":"b"}])
    );
    assert_eq!(d["unsubscribed"], json!(["misc"]));
}
#[test]
fn k163_static_heads() {
    assert_eq!(
        diff(&json!({"arch":"abc"}), &json!({"arch":"abc"}))["changed"],
        json!([])
    )
}
#[test]
fn k164_closed() {
    assert_eq!(
        diff(&json!({"arch":"a","other":"b"}), &json!({}))["vanished"],
        json!(["arch"])
    );
}
#[test]
fn k177_rules() {
    for (text, rule) in [
        ("AKIAIOSFODNN7EXAMPLE", "aws-access-key-id"),
        ("ghp_a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8", "github-token"),
        ("-----BEGIN OPENSSH PRIVATE KEY-----", "private-key-block"),
        (
            "postgres://svc:8Jd0aQ2mZk91@db.invalid",
            "connection-string-password",
        ),
        ("xoxb-1234567890-abcdefghijkl", "slack-token"),
    ] {
        assert!(scan(text).iter().any(|x| x["rule"] == rule), "{rule}")
    }
}
#[test]
fn k178_sanitized() {
    let value = "AKIAIOSFODNN7EXAMPLE";
    let e = policy::check(value).unwrap_err();
    assert!(!format!("{e:#} {:?}", scan(value)).contains("AKIA"));
    assert_eq!(error_code(&e), "SECRET_DETECTED");
}
#[test]
fn k179_position() {
    let x = &scan("one\nline two AKIAIOSFODNN7EXAMPLE")[0];
    assert_eq!(x["line"], 2);
    assert_eq!(x["column"], 10);
}
#[test]
fn k180_placeholder() {
    for text in [
        "Password rotation policy",
        "password = <your-password-here>",
        "token: REDACTED",
        "api_key = xxxxxxxxxxxx",
        "secret sauce",
        "password: hunter2",
    ] {
        assert!(scan(text).is_empty());
    }
}
#[test]
fn k181_assignment() {
    assert!(scan("password = passwords").is_empty());
    assert!(!scan("api_key = 8Jd0aQ2mZk91LpXvT3Ru7Yc5").is_empty());
}
#[test]
fn k182_entropy() {
    assert_eq!(policy::entropy(""), 0.);
    assert_eq!(policy::entropy("aaaa"), 0.);
    assert!(policy::entropy("8Jd0aQ2mZk91LpXv") > 3.2);
}
#[test]
fn k183_custom() {
    let re = regex::Regex::new(r"\bacme_[a-z0-9]{32}\b").unwrap();
    assert_eq!(
        policy::scan_with(
            "acme_abcdefghij0123456789abcdefghij01",
            &[("custom", re)],
            3.2
        )[0]["rule"],
        "custom"
    );
}
#[test]
fn k241_defaults() {
    let d = tempfile::tempdir().unwrap();
    let result = policy::local(d.path(), false).unwrap();
    assert_eq!(result["sources"], json!([]));
    assert_eq!(
        result["policy"]["approvals"],
        json!({"inboundWork":"remote","localAgents":[]})
    );
}
#[test]
fn k242_example() {
    let d = tempfile::tempdir().unwrap();
    let result = policy::local(d.path(), true).unwrap();
    assert_eq!(
        result["policy"],
        policy_at(include_str!("policy-template.txt")).unwrap()
    );
    assert!(policy::local(d.path(), true).is_err());
}
#[test]
fn k243_typo() {
    for doc in [
        "aprovals: {}",
        "approvals: {inboundWrok: never}",
        "activation: {mod: off}",
    ] {
        assert!(policy_at(doc).unwrap_err().to_string().contains("unknown"));
    }
}
#[test]
fn k244_invalid() {
    for doc in [
        "v: 2",
        "approvals: {inboundWork: none}",
        "approvals: {localAgents: ['../bad']}",
    ] {
        assert!(policy_at(doc).is_err())
    }
}
#[test]
fn k245_activation() {
    assert_eq!(policy_at("v: 1").unwrap()["activation"]["mode"], "off");
    assert_eq!(
        policy_at("activation: {mode: command, command: [notify], maxPerHour: 6}").unwrap()["activation"]
            ["command"],
        json!(["notify"])
    );
}
#[test]
fn k246_unbounded() {
    for v in [
        "mode: command",
        "mode: command, command: []",
        "mode: command, command: [42]",
        "maxPerHour: 0",
        "maxPerHour: 61",
        "maxPerHour: 1.5",
    ] {
        assert!(policy_at(&format!("activation: {{{v}}}")).is_err())
    }
}
#[test]
fn k247_empty() {
    assert_eq!(policy_at("").unwrap(), policy_at("v: 1").unwrap());
}
#[test]
fn k248_machine_root() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("agents/user");
    fs::create_dir_all(&home).unwrap();
    fs::write(
        d.path().join("policy.yaml"),
        "approvals: {inboundWork: always}",
    )
    .unwrap();
    fs::write(
        home.join("policy.yaml"),
        "approvals: {localAgents: [third]}",
    )
    .unwrap();
    let r = policy::local(&home, false).unwrap();
    assert_eq!(
        r["policy"]["approvals"],
        json!({"inboundWork":"always","localAgents":["third"]})
    );
    assert_eq!(arr(&r["sources"]).len(), 2);
}
#[test]
fn k249_origin() {
    assert!(check("remote", "alice", false));
    assert!(check("remote", "bob", true));
    assert!(!check("remote", "eve", true));
}
#[test]
fn k250_modes() {
    for (mode, x, y) in [
        ("never", true, true),
        ("remote", true, false),
        ("always", false, false),
    ] {
        assert_eq!(check(mode, "bob", true), x);
        assert_eq!(check(mode, "eve", false), y)
    }
}
#[test]
fn k261_machine_inheritance() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("agents/carol");
    let path = d.path().join("policy.yaml");
    fs::write(&path, "approvals: {inboundWork: always}").unwrap();
    let r = dispatch(&home, None, "policy", &json!({})).unwrap();
    assert_eq!(r["sources"], json!([path]));
    assert_eq!(r["policy"]["approvals"]["inboundWork"], "always");
}

#[test]
fn k176_pressure_reset() {
    let mut msgs: Vec<_> = (0..5)
        .map(|i| json!({"header":{"id":format!("{i}"),"thread":"0","authorKind":"agent"}}))
        .collect();
    assert_eq!(
        pressure(&msgs, "0", None, 6),
        json!({"consecutiveAgentMessages":5,"shouldPark":true})
    );
    msgs.push(json!({"header":{"id":"6","thread":"0","authorKind":"human"}}));
    assert_eq!(
        pressure(&msgs, "0", None, 6),
        json!({"consecutiveAgentMessages":0,"shouldPark":false})
    );
}

#[test]
fn missing_version_preserves_compatible_completed_inbox() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("new/agent/state.db");
    let db = State::open(&path).unwrap();
    db.add(
        &json!({"header":{"id":"a","room":"room","needs":"agent"}}),
        "entry",
    )
    .unwrap();
    assert!(db.complete("a", false, false).unwrap());
    db.0.execute("DELETE FROM meta WHERE key='schemaVersion'", [])
        .unwrap();
    drop(db);
    let db = State::open(&path).unwrap();
    assert_eq!(db.inbox(&json!({"processedOnly":true})).unwrap().len(), 1);
    assert_eq!(db.pending(None).unwrap(), 0);
}
#[test]
fn duplicate_grants_are_completely_revoked() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("approvals.json");
    let id = wire::ulid();
    let grant = json!({"kind":"task","room":"work","id":id,"approvedAt":now()});
    fs::write(&path, json!({"v":1,"approvals":[grant,grant]}).to_string()).unwrap();
    assert_eq!(policy::grants(&path).unwrap().len(), 2);
    assert_eq!(
        policy::approve(&path, "approveRevoke", &grant).unwrap()["revoked"],
        true
    );
    assert!(policy::grants(&path).unwrap().is_empty());
}
