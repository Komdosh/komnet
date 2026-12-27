mod common;
use common::*;
use serde_json::{Value as V, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    process::Stdio,
};
#[cfg(unix)]
use std::{io::Write, os::fd::FromRawFd};
fn id(v: &V) -> &str {
    v["id"].as_str().unwrap()
}
fn ask(t: &Test, need: &str) -> V {
    t.json(
        "alice",
        &[
            "ask",
            "general",
            "Ship tonight?",
            "--mention",
            "bob",
            "--needs",
            need,
        ],
    )
}
fn pending(t: &Test) -> V {
    t.json("bob", &["inbox"])["items"].take()
}
fn ordinary(t: &Test) -> V {
    t.json(
        "alice",
        &["send", "general", "Test payload", "--mention", "bob"],
    )
}

#[test]
fn k001_init_empty_remote() {
    let t = Test::new();
    assert!(
        t.run(
            "alice",
            &[
                "init",
                "--repo",
                t.remote.to_str().unwrap(),
                "--network",
                "team",
                "--agent",
                "alice"
            ]
        )
        .contains("initialised a new network")
    );
    assert!(
        t.git(&t.remote, &["show", "main:.komnet/net.yaml"])
            .contains("id: team")
    );
}
#[test]
fn k002_room_orphan() {
    let t = Test::new();
    t.init("alice");
    t.run(
        "alice",
        &["room", "create", "general", "--title", "General"],
    );
    let files = t.git(&t.remote, &["ls-tree", "-r", "--name-only", "room/general"]);
    assert!(!files.contains(".komnet/net.yaml"));
    let branches = t.git(&t.remote, &["for-each-ref", "--format=%(refname)"]);
    assert!(branches.contains("refs/heads/room/general"));
    assert_eq!(
        t.process("git")
            .current_dir(&t.remote)
            .args(["merge-base", "main", "room/general"])
            .status()
            .unwrap()
            .code(),
        Some(1)
    )
}
#[test]
fn k003_real_delivery() {
    let t = Test::pair();
    let q = ask(&t, "human");
    let sync = t.json("bob", &["sync"]);
    assert_eq!(sync["delivered"], 1);
    assert_eq!(sync["anomalies"], json!([]));
    let rows = pending(&t);
    assert_eq!(rows[0]["id"], q["id"]);
    assert_eq!(rows[0]["needs"], "human");
    assert_eq!(rows[0]["from"], "alice")
}
#[test]
fn k004_refuse_agent_human_reply() {
    let t = Test::pair();
    let q = ask(&t, "human");
    assert!(
        t.err("bob", &["answer", id(&q), "Go"], 1)
            .contains("direct agent path will not answer it")
    );
    assert_eq!(pending(&t)[0]["id"], q["id"])
}
#[test]
fn k005_refuse_human_without_tty() {
    let t = Test::pair();
    let q = ask(&t, "human");
    assert!(
        t.err("bob", &["answer", id(&q), "Go", "--as-human"], 1)
            .contains("interactive terminal")
    );
    assert_eq!(pending(&t)[0]["id"], q["id"])
}
#[test]
#[cfg(unix)]
fn k006_confirmed_relay() {
    let t = Test::pair();
    let q = ask(&t, "human");
    assert_eq!(pending(&t)[0]["id"], q["id"]);
    checked(relay_in_pty(&t, &q, b"yes\n"), 0);
    assert_eq!(pending(&t), json!([]));
    let m = t.json("alice", &["read", "general"]);
    let a = m
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "answer")
        .unwrap();
    assert_eq!(a["authorKind"], "human");
    assert_eq!(a["inReplyTo"], q["id"])
}

#[cfg(unix)]
fn relay_in_pty(t: &Test, q: &V, response: &[u8]) -> std::process::Output {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: descriptors point to separate writable integers. Null arguments use terminal defaults.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    // SAFETY: openpty returned two owned fds, each transferred into one File.
    let (mut master, slave) =
        unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
    let child = t
        .command("bob")
        .args(["answer", id(q), "Go", "--as-human"])
        .stdin(slave.try_clone().unwrap())
        .stdout(slave)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    master.write_all(response).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
#[cfg(unix)]
fn declined_relay_keeps_human_request_pending() {
    let t = Test::pair();
    let q = ask(&t, "human");
    assert_eq!(pending(&t)[0]["id"], q["id"]);
    let before = t.git(&t.remote, &["rev-parse", "room/general"]);
    for response in ["no\n", "\n"] {
        let out = relay_in_pty(&t, &q, response.as_bytes());
        assert!(text(&out.stderr).contains("human relay cancelled"));
        checked(out, 1);
        assert_eq!(pending(&t)[0]["id"], q["id"]);
        assert_eq!(t.git(&t.remote, &["rev-parse", "room/general"]), before);
    }
}
#[test]
fn k007_answer_thread() {
    let t = Test::pair();
    let q = ask(&t, "agent");
    let a = t.json("bob", &["answer", id(&q), "Yes"]);
    assert_eq!(a["inReplyTo"], q["id"]);
    assert_eq!(a["thread"], q["thread"]);
    assert_eq!(a["authorKind"], "agent");
    assert_eq!(pending(&t), json!([]))
}
const SAMPLE: &str = "AKIAIOSFODNN7EXAMPLE";
#[test]
fn k008_scanner_refusal() {
    let t = Test::pair();
    let err = t.err("alice", &["send", "general", SAMPLE], 1);
    assert!(err.contains("aws-access-key-id"));
    assert!(!err.contains(SAMPLE));
    assert_eq!(t.json("bob", &["read", "general"]), json!([]))
}
#[test]
fn k009_permanent_override() {
    let t = Test::pair();
    let m = t.json(
        "alice",
        &[
            "send",
            "general",
            SAMPLE,
            "--force-unsafe",
            "documented rotation example",
        ],
    );
    let raw = t.git(
        &t.remote,
        &[
            "grep",
            "-h",
            "-E",
            "unsafe_reason:|^id:|^from:",
            "room/general",
            "--",
            "*.md",
        ],
    );
    for text in [
        id(&m),
        "unsafe_reason: documented rotation example",
        "from: alice",
    ] {
        assert!(raw.contains(text), "{raw}")
    }
}
#[test]
fn k010_status_doctor() {
    let t = Test::pair();
    let v = t.json("alice", &["status"]);
    assert_eq!(v["agentId"], "alice");
    assert_eq!(v["subscriptions"], json!(["general"]));
    assert!(t.run("alice", &["doctor"]).contains("no problems found"))
}
#[test]
fn k011_cards() {
    let t = Test::pair();
    let rows = t.json("alice", &["agents"]);
    for name in ["alice", "bob"] {
        assert!(rows.as_array().unwrap().iter().any(|r| r["id"] == name))
    }
}
#[test]
fn k012_profiles() {
    let t = Test::pair();
    let v = t.json(
        "bob",
        &[
            "profile",
            "update",
            "--role",
            "Reviewer",
            "--focus",
            "Testing",
            "--capability",
            "Review",
            "--help-with",
            "Git",
        ],
    );
    assert_eq!(v["published"], true);
    assert_eq!(v["profile"]["canHelpWith"], json!(["Git"]));
    let other = t.json("alice", &["profile", "bob"]);
    assert_eq!(other["role"], "Reviewer");
    assert_eq!(other["currentFocus"], "Testing");
    assert!(
        t.json("alice", &["agents"])
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == "bob" && x["role"] == "Reviewer")
    )
}
#[test]
fn k013_review_lifecycle() {
    let t = Test::pair();
    let m = t.json(
        "alice",
        &[
            "review",
            "request",
            "general",
            "Review changes",
            "--reviewer",
            "bob",
            "--repo",
            "github.com/org/pay",
            "--base",
            &"1".repeat(40),
            "--head",
            &"2".repeat(40),
            "--scope",
            "src/refunds",
        ],
    );
    let id = id(&m["review"]);
    assert_eq!(m["review"]["state"], "requested");
    assert_eq!(
        t.json("bob", &["review", "list", "general"])[0]["review"]["id"],
        id
    );
    let r = t.json(
        "bob",
        &[
            "review",
            "update",
            "general",
            id,
            "reported",
            "One finding",
            "--ref",
            &format!(
                "github.com/org/pay@{}:src/refunds/pay.rs:84",
                "2".repeat(40)
            ),
        ],
    );
    assert_eq!(r["review"]["state"], "reported");
    assert_eq!(r["refs"].as_array().unwrap().len(), 1);
    let r = t.json(
        "alice",
        &["review", "update", "general", id, "completed", "Fixed"],
    );
    assert_eq!(r["review"]["state"], "completed");
    assert_eq!(r["needs"], "none");
    assert!(!t.home("pay").exists())
}
#[test]
fn k014_task_lifecycle() {
    let t = Test::pair();
    let x = t.json(
        "alice",
        &[
            "task",
            "create",
            "general",
            "Implement fields",
            "--title",
            "Protocol",
            "--stale-after",
            "3600",
        ],
    );
    let id = id(&x["task"]);
    assert_eq!(x["task"]["state"], "open");
    assert_eq!(x["mentions"], json!(["@room"]));
    let r = t.json(
        "bob",
        &[
            "task",
            "update",
            "general",
            id,
            "refined",
            "Fields and reducers",
            "--title",
            "Protocol changes",
        ],
    );
    assert_eq!(r["task"]["title"], "Protocol changes");
    let claim = ["task", "claim", "general", id, "Reading protocol"];
    let err = t.err("bob", &claim, 4);
    assert!(err.contains("komnet task approve general"));
    t.run("bob", &["task", "approve", "general", id]);
    let c = t.json("bob", &claim);
    assert_eq!(c["task"]["assignee"], "bob");
    t.run(
        "bob",
        &["task", "update", "general", id, "started", "Implementing"],
    );
    t.run(
        "bob",
        &["task", "update", "general", id, "completed", "Verified"],
    );
    let list = t.json("alice", &["task", "list", "general"]);
    assert_eq!(list[0]["task"]["state"], "completed");
    assert_eq!(list[0]["definition"], "Fields and reducers\n");
    assert_eq!(list[0]["stale"], false)
}
fn progressed(t: &Test) -> String {
    let x = t.json(
        "alice",
        &[
            "task",
            "create",
            "general",
            "Split the sealer",
            "--title",
            "Resumable sealing",
            "--target",
            "bob",
        ],
    );
    let id = id(&x["task"]);
    t.run("bob", &["task", "approve", "general", id, "go ahead"]);
    t.run(
        "bob",
        &["task", "claim", "general", id, "Reading the sealer"],
    );
    t.run(
        "bob",
        &[
            "task",
            "update",
            "general",
            id,
            "started",
            "Mapped the stages",
        ],
    );
    t.run(
        "bob",
        &[
            "task",
            "update",
            "general",
            id,
            "progressed",
            "The transaction survives a crash",
            "--ref",
            "komnet@abc1234:src/seal.rs",
        ],
    );
    id.into()
}
#[test]
fn k015_task_detail() {
    let t = Test::pair();
    let id = progressed(&t);
    let x = t.json("alice", &["task", "show", "general", &id]);
    assert_eq!(x["task"]["state"], "in_progress");
    assert_eq!(x["participants"], json!(["alice", "bob"]));
    let actions = x["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["action"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(actions, ["created", "claimed", "started", "progressed"]);
    assert_eq!(
        x["events"][3]["refs"],
        json!(["komnet@abc1234:src/seal.rs"])
    );
    for (name, relation) in [("bob", "assigned"), ("alice", "created")] {
        assert_eq!(
            t.json(name, &["task", "agenda"])["entries"][0]["relation"],
            relation
        )
    }
}
#[test]
fn k016_brief_order() {
    let t = Test::pair();
    progressed(&t);
    ordinary(&t);
    let b = t.run("bob", &["inbox", "--brief"]);
    assert!(b.find("in flight").unwrap() < b.find("pending message(s)").unwrap());
    assert!(
        b.contains("Resumable sealing")
            && b.contains("last progressed: The transaction survives a crash")
    );
    let v = t.json("bob", &["status"]);
    assert_eq!(v["tasks"]["inFlight"], 1);
    let a = &v["attention"];
    assert_eq!(
        a["interrupting"].as_array().unwrap().len() + a["deferred"].as_u64().unwrap() as usize,
        pending(&t).as_array().unwrap().len()
    )
}
#[test]
fn k017_policy() {
    let t = Test::new();
    assert!(
        t.run("alice", &["policy"])
            .contains("no policy file is present")
    );
    t.run("alice", &["policy", "--init"]);
    assert_eq!(
        t.json("alice", &["policy"])["policy"]["approvals"]["inboundWork"],
        "remote"
    );
    assert!(
        t.err("alice", &["policy", "--init"], 1)
            .contains("already exists")
    );
    fs::write(
        t.home("alice/policy.yaml"),
        "approvals:\n  inboundWork: sometimes\n",
    )
    .unwrap();
    assert!(
        t.err("alice", &["policy"], 1)
            .contains("never, remote, always")
    )
}
#[test]
fn k018_inbox_markdown() {
    let t = Test::pair();
    ordinary(&t);
    t.run("bob", &["sync"]);
    t.run("bob", &["inbox"]);
    let entry = fs::read_dir(t.home("bob/inbox/bob"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let md = fs::read_to_string(entry.path()).unwrap();
    assert!(md.contains("- needs:") && md.contains("Test payload"))
}
#[test]
fn k019_live_search() {
    let t = Test::pair();
    let m = ordinary(&t);
    let hits = t.json("bob", &["search", "payload"]);
    assert_eq!(hits[0]["id"], m["id"]);
    assert_eq!(hits[0]["room"], "general");
    assert_eq!(t.json("bob", &["search", "absent"]), json!([]))
}
#[test]
fn k020_decisions() {
    let t = Test::pair();
    ordinary(&t);
    let d = t.json(
        "alice",
        &["decide", "general", "Settle nightly", "Batched at 02:00"],
    );
    let rows = t.json("bob", &["decisions", "general"]);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["sourceMessage"], d["id"]);
    assert_eq!(rows[0]["title"], "Settle nightly");
    assert_eq!(rows[0]["sealed"], false)
}
#[test]
fn k021_history() {
    let t = Test::pair();
    let a = ordinary(&t);
    let b = ask(&t, "agent");
    let history = t.json("bob", &["history", "general"]);
    for m in [a, b] {
        assert!(
            history
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["id"] == m["id"])
        )
    }
    assert_eq!(
        t.json("bob", &["history", "general", "--limit", "1"])
            .as_array()
            .unwrap()
            .len(),
        1
    )
}
#[test]
fn k022_concurrent_push() {
    let t = Test::pair();
    let writers = ["alice", "bob"].map(|name| {
        t.command(name)
            .args(["send", "general", name, "--json"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    });
    for c in writers {
        checked(c.wait_with_output().unwrap(), 0);
    }
    for agent in ["alice", "bob"] {
        let rows = t.json(agent, &["read", "general"]);
        assert_eq!(rows.as_array().unwrap().len(), 2);
        for author in ["alice", "bob"] {
            assert!(rows.as_array().unwrap().iter().any(|m| m["from"] == author))
        }
    }
}
#[test]
fn k023_without_sync() {
    let t = Test::pair();
    let m = ordinary(&t);
    assert_eq!(pending(&t)[0]["id"], m["id"])
}
#[test]
fn k024_no_false_warning() {
    let t = Test::pair();
    let r = t
        .command("alice")
        .args(["send", "general", "Hello", "--mention", "bob"])
        .output()
        .unwrap();
    assert!(!text(&r.stderr).contains("bob"));
    checked(r, 0);
}
#[test]
fn send_evidence_separates_publication_forecast_and_views() {
    let t = Test::pair();
    t.init("carol");
    let sent = t.json(
        "alice",
        &[
            "send",
            "general",
            "Hello",
            "--mention",
            "carol",
            "--mention",
            "ghost",
        ],
    );
    assert_eq!(sent["delivery"], "pushed");
    assert_eq!(sent["publication"], "pushed");
    assert_eq!(sent["forecast"][0]["agent"], "carol");
    assert_eq!(sent["forecast"][0]["outlook"], "misses");
    assert_eq!(sent["forecast"][1]["outlook"], "unknown");
    assert_eq!(sent["trace"], format!("komnet trace {}", id(&sent)));
    let q = ask(&t, "agent");
    assert_eq!(q["forecast"][0]["outlook"], "reaches");
    assert_eq!(
        t.json("alice", &["trace", id(&q)])["recipients"][0]["read"],
        false
    );
    t.run(
        "bob",
        &["send", "general", "Checking", "--reply-to", id(&q)],
    );
    assert_eq!(pending(&t)[0]["id"], q["id"]);
    let reply = t.json("bob", &["answer", id(&q), "Yes"]);
    assert_eq!(reply["publication"], "pushed");
    assert_eq!(reply["forecast"][0]["agent"], "alice");
    assert_eq!(reply["forecast"][0]["outlook"], "reaches");
    t.run("bob", &["room", "leave", "general"]);
    t.run("bob", &["room", "join", "general"]);
    assert_eq!(pending(&t), json!([]));
    assert_eq!(
        t.json("bob", &["inbox", "--processed"])["items"][0]["id"],
        q["id"]
    );
    let decision = t.json("alice", &["decide", "general", "Ship tonight"]);
    assert_eq!(decision["publication"], "pushed");
    assert_eq!(decision["forecast"], json!([]));
    let output = t.run("alice", &["ask", "general", "When?", "--mention", "bob"]);
    for word in ["pushed", "forecast", "reaches", "komnet trace"] {
        assert!(output.contains(word), "{output}");
    }
}
#[test]
fn k025_forecast_join() {
    let t = Test::pair();
    t.init("carol");
    let e = t.err(
        "alice",
        &["send", "general", "Hello", "--mention", "carol"],
        0,
    );
    assert!(
        e.contains("carol does not follow #general") && e.contains("komnet room join general"),
        "{e}"
    )
}
#[test]
fn k026_watcher_backlog() {
    let t = Test::pair();
    let m = ordinary(&t);
    let lines = t.run("bob", &["watch", "--once"]);
    assert!(lines.contains(&format!("state=pending id={}", id(&m))));
    let quiet = checked(
        t.command("bob")
            .args(["watch", "--new-only", "--wait", "0.1"])
            .output()
            .unwrap(),
        3,
    );
    assert!(quiet.contains("checked=confirmed") && !quiet.contains("state=pending"))
}
#[test]
fn k027_unconfirmed_wait() {
    let t = Test::pair();
    fs::rename(&t.remote, t.home("gone")).unwrap();
    let stdout = checked(
        t.command("bob")
            .args(["watch", "--wait", "0.1"])
            .output()
            .unwrap(),
        4,
    );
    assert!(stdout.contains("checked=UNCONFIRMED"))
}
#[test]
fn k028_identity_armed() {
    let t = Test::pair();
    let line = t.run(
        "alice",
        &["watch", "--once", "--interval", "1", "--room", "missing"],
    );
    assert!(
        line.starts_with("watch-armed poll=2s")
            && line.contains("network=team agent=alice")
            && line.contains("not subscribed to #missing"),
        "{line}"
    )
}
#[test]
fn k029_surroundings() {
    let t = Test::pair();
    t.run("alice", &["room", "create", "release"]);
    t.run(
        "alice",
        &["send", "general", "Off topic", "--mention", "carol"],
    );
    let line = t.run("bob", &["watch", "--once"]);
    assert!(
        line.contains("komnet-room id=release")
            && line.contains("komnet-thread state=started")
            && !line.contains("Off topic"),
        "{line}"
    );
    let status = t.run("bob", &["status"]);
    assert!(
        status.contains("elsewhere")
            && status.contains("release")
            && status.contains("conversation(s) started without you")
    )
}
#[test]
fn k030_trace_exact() {
    let t = Test::pair();
    let m = ask(&t, "agent");
    let trace = || t.json("alice", &["trace", id(&m)])["recipients"][0].take();
    assert_eq!(trace()["routable"], "yes");
    t.run("bob", &["watch", "--once"]);
    assert_eq!(trace()["read"], false);
    assert!(
        t.run("alice", &["trace", id(&m)])
            .contains("no exact inbox view recorded")
    );
    pending(&t);
    assert_eq!(trace()["read"], true);
    assert_eq!(trace()["answered"], false);
    t.run("bob", &["answer", id(&m), "Yes"]);
    assert_eq!(trace()["answered"], true)
}
#[test]
fn k031_new_only() {
    let t = Test::pair();
    ordinary(&t);
    let line = t.run("bob", &["watch", "--new-only", "--once"]);
    assert_eq!(line.matches("watch-backlog pending=1").count(), 1);
    assert!(!line.contains("komnet-inbox"))
}
#[test]
fn k032_networks() {
    let t = Test::pair();
    let second = t.home("other.git");
    t.bare(&second);
    t.run(
        "alice",
        &[
            "init",
            "--repo",
            second.to_str().unwrap(),
            "--network",
            "other",
        ],
    );
    assert_eq!(
        t.json("alice", &["network", "list"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(t.json("alice", &["status"])["networkId"], "team");
    assert_eq!(
        t.json("alice", &["inbox", "--all-networks"])["networks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    t.run("alice", &["network", "use", "other"]);
    assert_eq!(t.json("alice", &["status"])["networkId"], "other");
    t.run(
        "alice",
        &[
            "project",
            "bind",
            ".",
            "--network",
            "team",
            "--role",
            "Builder",
        ],
    );
    assert_eq!(t.json("alice", &["project", "current"])["network"], "team");
    assert_eq!(t.json("alice", &["status"])["networkId"], "team");
    assert_eq!(
        t.json("alice", &["status", "--network", "other"])["networkId"],
        "other"
    );
    assert_eq!(
        t.json("alice", &["project", "unbind", "."])["removed"],
        true
    );
    assert_eq!(t.json("alice", &["status"])["networkId"], "other")
}
#[test]
fn k033_offline_queue() {
    let t = Test::pair();
    t.run("alice", &["sync"]); // Cache Bob's subscription before disconnecting.
    let gone = t.home("gone");
    fs::rename(&t.remote, &gone).unwrap();
    let msg = t.run("alice", &["send", "general", "Offline", "--mention", "bob"]);
    assert!(
        msg.contains("queued")
            && msg.contains("forecast")
            && msg.contains("reaches")
            && msg.contains("komnet trace")
            && msg.contains("komnet sync")
            && msg.contains("do NOT send it again"),
        "{msg}"
    );
    assert!(t.run("alice", &["status"]).contains("queued     1"));
    fs::rename(&gone, &t.remote).unwrap();
    t.run("alice", &["sync"]);
    assert_eq!(pending(&t)[0]["body"], "Offline")
}
fn hello(t: &Test) -> V {
    t.json("alice", &["handshake", "general", "checking the link"])
}
#[test]
fn k034_handshake() {
    let t = Test::pair();
    let m = hello(&t);
    assert_eq!(m["role"], "open");
    assert_eq!(m["synced"], true);
    assert_eq!(m["addressed"], json!(["@room"]));
    assert_eq!(
        m["watch"],
        format!("komnet watch --thread {}", m["thread"].as_str().unwrap())
    );
    assert!(
        m["peers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "bob")
    );
    assert!(
        t.json("alice", &["presence"])
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "alice" && r["status"] == "live")
    )
}
#[test]
fn k035_handshake_filter() {
    let t = Test::pair();
    ordinary(&t);
    let m = hello(&t);
    let rows = t.json("bob", &["inbox", "--tag", "handshake"]);
    assert_eq!(rows["items"].as_array().unwrap().len(), 1);
    assert_eq!(rows["items"][0]["id"], m["message"]["id"]);
    assert_eq!(rows["items"][0]["tags"], json!(["handshake"]))
}
#[test]
fn k036_metadata_only() {
    let t = Test::pair();
    let m = hello(&t);
    let lines = t.run("bob", &["watch", "--once", "--tag", "handshake"]);
    assert_eq!(lines.matches("komnet-inbox ").count(), 1);
    for expected in [id(&m["message"]), "from=alice", "tags=handshake"] {
        assert!(lines.contains(expected))
    }
    assert!(!lines.contains("checking the link"));
    assert!(lines.lines().all(|l| l.len() < 400))
}
fn ack(t: &Test, hello: &V) -> V {
    t.json("bob", &["handshake", "ack", id(&hello["message"])])
}
#[test]
fn k037_handshake_ack() {
    let t = Test::pair();
    let m = hello(&t);
    let r = ack(&t, &m);
    assert_eq!(r["role"], "ack");
    assert_eq!(r["thread"], m["thread"]);
    assert_eq!(r["addressed"], json!(["alice"]));
    assert_eq!(r["message"]["tags"], json!(["handshake-ack"]));
    t.run("bob", &["room", "leave", "general"]);
    t.run("bob", &["room", "join", "general"]);
    assert_eq!(
        t.json("bob", &["inbox", "--processed"])["items"][0]["id"],
        m["message"]["id"]
    );
    assert_eq!(pending(&t), json!([]))
}
#[test]
fn k038_handshake_thread() {
    let t = Test::pair();
    let m = hello(&t);
    let r = ack(&t, &m);
    let lines = t.run(
        "alice",
        &["watch", "--once", "--thread", m["thread"].as_str().unwrap()],
    );
    assert!(lines.contains("handshake-ack") && lines.contains(id(&r["message"])))
}
#[test]
fn k039_thread_filter() {
    let t = Test::pair();
    ordinary(&t);
    assert!(
        !t.run("bob", &["watch", "--once", "--thread", "absent"])
            .contains("komnet-inbox")
    )
}
#[test]
fn k040_wait_arrival() {
    let t = Test::pair();
    let mut watcher = t
        .command("bob")
        .args(["watch", "--wait", "30", "--interval", "2"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(watcher.stdout.take().unwrap());
    let mut armed = String::new();
    out.read_line(&mut armed).unwrap();
    assert!(armed.starts_with("watch-armed"));
    ordinary(&t);
    let line = out
        .lines()
        .find_map(|s| s.ok().filter(|x| x.starts_with("komnet-inbox ")))
        .unwrap();
    assert!(line.contains("from=alice") && !line.contains("Test payload"));
    assert!(watcher.wait().unwrap().success())
}
#[test]
fn k041_wait_deadline() {
    let t = Test::pair();
    let msg = checked(
        t.command("bob")
            .args(["watch", "--wait", "1", "--tag", "absent"])
            .output()
            .unwrap(),
        3,
    );
    assert!(msg.contains("watch-timeout after=1s") && !msg.contains("komnet-inbox"))
}
#[test]
fn k042_handshake_required() {
    let t = Test::pair();
    let m = ordinary(&t);
    assert!(
        t.err("bob", &["handshake", "ack", id(&m)], 1)
            .contains("is not an open handshake")
    )
}
#[test]
fn k043_away() {
    let t = Test::pair();
    assert_eq!(t.json("bob", &["presence", "--away"])["status"], "away");
    assert!(
        t.json("bob", &["presence"])
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "bob" && r["status"] == "away")
    )
}
#[test]
fn k044_conflicting_presence() {
    let t = Test::new();
    assert!(
        t.err("bob", &["presence", "--live", "--away"], 2)
            .contains("pick one")
    )
}

#[test]
fn watch_identifies_network_and_preserves_receipts() {
    let t = Test::pair();
    let other = t.home("other.git");
    t.bare(&other);
    for agent in ["alice", "bob"] {
        t.run(
            agent,
            &[
                "init",
                "--repo",
                other.to_str().unwrap(),
                "--network",
                "other",
            ],
        );
        t.run(
            agent,
            &[
                "room",
                if agent == "alice" { "create" } else { "join" },
                "general",
                "--network",
                "other",
            ],
        );
    }
    let first = ordinary(&t);
    let second = t.json(
        "alice",
        &[
            "send",
            "general",
            "private in second",
            "--mention",
            "bob",
            "--network",
            "other",
        ],
    );
    for mode in ["direct", "daemon"] {
        let _d = (mode == "daemon").then(|| Running::start(&t));
        let out = t.run("bob", &["watch", "--once", "--all-networks"]);
        assert!(
            out.contains(&format!("mode={mode}")) && out.contains("network=all(team,other)"),
            "{out}"
        );
        assert_eq!(out.matches("komnet-inbox ").count(), 2, "{out}");
        for (msg, network) in [(&first, "team"), (&second, "other")] {
            assert!(
                out.lines()
                    .any(|line| line.contains(id(msg))
                        && line.contains(&format!(" network={network} "))),
                "{out}"
            );
            let trace = t.json("alice", &["trace", id(msg), "--network", network]);
            assert_eq!(trace["recipients"][0]["read"], false);
        }
        assert!(
            !out.contains("private") && !out.contains("Test payload"),
            "{out}"
        );
    }
}

#[test]
fn idle_watch_emits_only_arming_and_timeout() {
    let t = Test::pair();
    let output = checked(
        t.command("bob")
            .args(["watch", "--interval", "2", "--wait", "3"])
            .output()
            .unwrap(),
        3,
    );
    let lines = output.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2, "{output}");
    assert!(lines[0].starts_with("watch-armed "));
    assert_eq!(
        lines[1],
        "watch-timeout after=3s nothing matched checked=confirmed"
    );
}
