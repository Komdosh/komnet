mod common;
use common::*;
use serde_json::json;
use std::{
    fs,
    io::{BufRead, BufReader},
    process::Stdio,
    time::Duration,
};

#[cfg(unix)]
use std::{io::Write, os::unix::fs::PermissionsExt, path::Path};
#[cfg(unix)]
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
    #[cfg(unix)]
    let key = key(&t);
    #[cfg(windows)]
    let key = q["replyKey"].as_str().unwrap().to_owned();
    assert!(key.parse::<u32>().is_ok());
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
    #[cfg(unix)]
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
#[cfg(unix)]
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

#[test]
fn relay_announces_one_outage_and_recovery() {
    let t = Test::pair();
    let config = t.home("bob/config.yaml");
    let parked = t.home("parked.yaml");
    fs::rename(&config, &parked).unwrap();
    let mut relay = t
        .command("bob")
        .args(["gateway", "watch-inbox"])
        .env("KOMNET_RELAY_POLL_MS", "2000")
        .env("KOMNET_NETWORK", "team")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = relay.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let _ = tx.send(line.unwrap());
        }
    });
    let next = || rx.recv_timeout(Duration::from_secs(25));
    let armed = next();
    let degraded = next();
    fs::rename(&parked, &config).unwrap();
    let recovered = next();
    relay.kill().unwrap();
    relay.wait().unwrap();
    reader.join().unwrap();
    assert!(armed.unwrap().starts_with("relay-armed "));
    assert!(
        degraded
            .unwrap()
            .starts_with("relay-degraded consecutive-failures=3")
    );
    assert_eq!(
        recovered.unwrap(),
        "relay-recovered komnet inbox reachable again"
    );
}

#[cfg(unix)]
fn install_tree(src: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        let target = destination.join(entry.file_name());
        if kind.is_dir() {
            install_tree(&entry.path(), &target);
        } else {
            assert!(kind.is_file());
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
#[cfg(unix)]
fn install_local_marketplace_and_exercise_declared_hooks() {
    let t = Test::pair();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bin = t.home("user/.local/bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(BIN, bin.join("komnet")).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let project = t.root.path().canonicalize().unwrap();
    let question = t.json(
        "alice",
        &["ask", "general", "Private prompt", "--mention", "bob"],
    );
    let pending = t.home("bob/gateway/replies").join(key(&t)).join("pending");
    fs::create_dir_all(&pending).unwrap();
    fs::write(pending.join("receipt--general--alice.md"), "Private answer").unwrap();
    let read_json = |path: &Path| parse(&fs::read_to_string(path).unwrap());
    for (host, market) in [
        ("claude", ".claude-plugin/marketplace.json"),
        ("codex", ".agents/plugins/marketplace.json"),
    ] {
        let catalog = read_json(&source.join(market));
        assert_eq!(catalog["name"], "komnet");
        let entries = catalog["plugins"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        for entry in entries {
            let name = entry["name"].as_str().unwrap();
            assert!(matches!(name, "komnet" | "komnet-gateway"));
            let gateway = name == "komnet-gateway";
            let origin = entry["source"]
                .as_str()
                .or_else(|| entry["source"]["path"].as_str())
                .unwrap();
            let src = source.join(origin).canonicalize().unwrap();
            assert!(src.starts_with(source.join("plugins").canonicalize().unwrap()));
            let target = t.home("plugin cache").join(host).join(name);
            install_tree(&src, &target);
            let manifest = read_json(&target.join(format!(".{host}-plugin/plugin.json")));
            assert_eq!(manifest["name"], name);
            assert!(target.join("README.md").is_file());
            if host == "codex" {
                assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
                for key in ["hooks", "skills"] {
                    assert!(target.join(manifest[key].as_str().unwrap()).exists());
                }
            }
            let mut skill_count = 0;
            for skill in fs::read_dir(target.join("skills")).unwrap() {
                let skill = skill.unwrap();
                if !skill.file_type().unwrap().is_dir() {
                    continue;
                }
                let content = fs::read_to_string(skill.path().join("SKILL.md")).unwrap();
                assert!(content.starts_with("---\nname: "));
                assert!(!content.contains(".mjs"));
                if host == "codex" {
                    assert!(skill.path().join("agents/openai.yaml").is_file());
                }
                skill_count += 1;
            }
            assert_eq!(
                skill_count,
                match (host, gateway) {
                    (_, true) => 2,
                    ("claude", false) => 7,
                    _ => 8,
                }
            );
            if !gateway {
                let mcp = read_json(&target.join(".mcp.json"));
                assert_eq!(
                    mcp["mcpServers"]["komnet"],
                    json!({"command":"komnet","args":["mcp"]})
                );
            } else {
                assert!(!target.join(".mcp.json").exists());
            }
            let hooks = read_json(&target.join(if host == "claude" {
                "hooks/hooks.json"
            } else {
                "hooks.json"
            }));
            let command = hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"]
                .as_str()
                .unwrap();
            let run = |agent: &str| {
                t.process("/bin/sh")
                    .args(["-c", command])
                    .env("PATH", &path)
                    .env("KOMNET_HOME", t.home(agent))
                    .env("CLAUDE_PLUGIN_ROOT", &target)
                    .env("PWD", &project)
                    .env("CLAUDE_PROJECT_DIR", &project)
                    .output()
                    .unwrap()
            };
            let idle = run("unconfigured");
            assert!(idle.stderr.is_empty(), "{}", text(&idle.stderr));
            assert_eq!(checked(idle, 0), "");
            let active = checked(run("bob"), 0);
            if gateway {
                assert!(
                    active.contains('1') && !active.contains("Private"),
                    "{active}"
                );
            } else {
                assert!(active.contains("Private prompt"), "{active}");
            }
            if host == "claude" && gateway {
                let preflight = |network: &str| {
                    t.process(target.join("scripts/preflight.sh").to_str().unwrap())
                        .env("KOMNET_HOME", t.home("bob"))
                        .env("PATH", &path)
                        .env("KOMNET_NETWORK", network)
                        .output()
                        .unwrap()
                };
                assert!(checked(preflight("missing"), 1).contains("Preflight failed"));
                let ready = checked(preflight("team"), 0);
                assert!(
                    ready.contains("Preflight OK") && !ready.contains("Private"),
                    "{ready}"
                );
                for dir in ["requests", "replies", "claimed"] {
                    assert!(t.home("bob/gateway").join(dir).is_dir());
                }
                let skill = fs::read_to_string(target.join("skills/relay/SKILL.md")).unwrap();
                let rules = skill
                    .split("An arriving inbox item is routed")
                    .nth(1)
                    .unwrap();
                let precedence = [
                    "needs: human",
                    "Thread match",
                    "Room subscription",
                    "No match",
                ]
                .map(|term| rules.find(term).unwrap());
                assert!(precedence.windows(2).all(|p| p[0] < p[1]));
                assert!(target.join("commands/relay.md").is_file());
            }
        }
    }
    let trace = t.json("alice", &["trace", question["id"].as_str().unwrap()]);
    assert_eq!(trace["recipients"][0]["read"], false);
    // The local queue remains available without exposing an executable on PATH or configuring a client network.
    let queued = checked(
        t.process(bin.join("komnet").to_str().unwrap())
            .env("PATH", "/usr/bin:/bin")
            .env("KOMNET_HOME", t.home("bob"))
            .args([
                "gateway",
                "queue-request",
                "--room",
                "general",
                "--body",
                "Question",
            ])
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(parse(&queued)["replyKey"], key(&t));
}
