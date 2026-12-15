mod common;
use common::*;
use serde_json::json;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    time::Duration,
};

fn key(t: &Test) -> String {
    let mut c = t
        .process("cksum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(
            t.root
                .path()
                .canonicalize()
                .unwrap()
                .as_os_str()
                .as_encoded_bytes(),
        )
        .unwrap();
    checked(c.wait_with_output().unwrap(), 0)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}
#[test]
fn gateway_round_trip() {
    let t = Test::new();
    let args = [
        "gateway",
        "queue-request",
        "--room",
        "general",
        "--body",
        "Question text",
        "--session",
        "debug tab",
    ];
    assert!(
        t.err("host", &args, 1)
            .contains("gateway request directory does not exist")
    );
    let root = t.home("host/gateway");
    fs::create_dir_all(root.join("requests")).unwrap();
    let queued = t.run("host", &args);
    assert!(!queued.contains("Question text"));
    let q = parse(&queued);
    assert_eq!(q["session"], "debug-tab");
    assert_eq!(q["state"], "queued");
    let key = key(&t);
    assert_eq!(q["replyKey"], key);
    let file = q["file"].as_str().unwrap();
    assert!(
        regex::Regex::new(
            r"^\d{17}-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.json$"
        )
        .unwrap()
        .is_match(file),
        "{file}"
    );
    let path = root.join("requests").join(file);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let payload = parse(&fs::read_to_string(path).unwrap());
    assert_eq!(payload["body"], "Question text");
    assert_eq!(payload["room"], "general");
    assert_eq!(payload["replyKey"], key);
    for room in ["../dir", "main", "Bad"] {
        t.err(
            "host",
            &["gateway", "queue-request", "--room", room, "--body", "x"],
            1,
        );
    }
    let replies = root.join("replies").join(&key);
    fs::create_dir_all(replies.join("pending")).unwrap();
    let name = "old--general--alice.md";
    fs::write(replies.join("pending").join(name), "Reply text").unwrap();
    let wait = t.run("host", &["gateway", "await-reply", "--key", &key]);
    assert!(wait.contains("room=general from=alice id=old") && !wait.contains("Reply text"));
    let list = parse(&t.run("host", &["gateway", "replies", "--list"]));
    assert_eq!(
        list,
        json!([{"id":"old","room":"general","from":"alice","file":name}])
    );
    for filename in ["../bad.md", "bad name.md", "nested/file.md"] {
        assert!(
            t.err("host", &["gateway", "replies", "--read", filename], 1)
                .contains("safe .md basename")
        )
    }
    let r = parse(&t.run("host", &["gateway", "replies", "--read", name]));
    assert_eq!(r["body"], "Reply text");
    let done = parse(&t.run("host", &["gateway", "replies", "--mark-delivered", name]));
    assert_eq!(done["state"], "delivered");
    assert!(!replies.join("pending").join(name).exists());
    assert_eq!(
        fs::read_to_string(replies.join("delivered").join(name)).unwrap(),
        "Reply text"
    );
    assert_eq!(parse(&t.run("host", &["gateway", "replies"])), json!([]))
}
#[test]
fn relay_wait_timeout() {
    let t = Test::new();
    let out = checked(
        t.command("host")
            .args(["gateway", "await-reply", "--key", "42", "--timeout", "10"])
            .output()
            .unwrap(),
        3,
    );
    assert!(out.contains("timed out after 10s with 0/1"))
}
#[test]
fn relay_claims_and_announces_metadata_only() {
    let t = Test::pair();
    let root = t.home("bob/gateway");
    fs::create_dir_all(root.join("requests")).unwrap();
    let file = "legacy.json";
    let record =
        json!({"session":"existing","room":"general","replyKey":"123","body":"private question"});
    fs::write(root.join("requests").join(file), record.to_string()).unwrap();
    let m = t.json(
        "alice",
        &["send", "general", "private answer", "--mention", "bob"],
    );
    let mut relay = t
        .command("bob")
        .args(["gateway", "watch-inbox"])
        .env("KOMNET_RELAY_POLL_MS", "1")
        .env("KOMNET_NETWORK", "team")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = relay.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let listener = std::thread::spawn(move || {
        for line in BufReader::new(lines).lines() {
            let _ = tx.send(line.unwrap());
        }
    });
    let events = (0..3)
        .map(|_| rx.recv_timeout(Duration::from_secs(20)))
        .collect::<Vec<_>>();
    relay.kill().unwrap();
    relay.wait().unwrap();
    listener.join().unwrap();
    let events = events.into_iter().map(Result::unwrap).collect::<Vec<_>>();
    assert!(events[0].starts_with("relay-armed poll=2000ms"));
    assert!(events[1].contains("relay-request file=legacy.json session=existing room=general"));
    assert!(events[2].contains(m["id"].as_str().unwrap()) && events[2].contains("from=alice"));
    assert!(!events.join("").contains("private"));
    assert!(!root.join("requests").join(file).exists());
    assert_eq!(
        parse(&fs::read_to_string(root.join("claimed").join(file)).unwrap()),
        record
    );
    assert_eq!(
        t.json("alice", &["trace", m["id"].as_str().unwrap()])["recipients"][0]["read"],
        false
    )
}
#[test]
fn plugin_hooks_silent_at_rest() {
    let t = Test::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    for path in [
        "claude/hooks/inbox-brief.sh",
        "claude-gateway/hooks/reply-brief.sh",
    ] {
        let output = t
            .process("/bin/sh")
            .arg(root.join(path))
            .env("PATH", "/usr/bin:/bin")
            .env("KOMNET_HOME", t.home("host"))
            .output()
            .unwrap();
        assert_eq!(checked(output, 0), "");
    }
    for path in ["claude/.mcp.json", "codex/.mcp.json"] {
        let v = parse(&fs::read_to_string(root.join(path)).unwrap());
        assert_eq!(v["mcpServers"]["komnet"]["args"], json!(["mcp"]))
    }
    let relay = fs::read_to_string(root.join("claude-gateway/commands/relay.md")).unwrap();
    assert!(relay.contains("thread match, then room subscription"));
    assert!(relay.contains("komnet gateway watch-inbox"));
}
