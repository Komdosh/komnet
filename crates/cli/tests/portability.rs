//! Exercise the real transport without Unix shell helpers or signal assumptions.
mod common;
use common::*;
use serde_json::{Value, json};
use std::fs;

#[test]
fn restart_after_abrupt_exit_keeps_the_exact_pending_request() {
    let t = Test::pair();
    let mut daemon = Running::start(&t);
    let request = t.json(
        "alice",
        &[
            "ask",
            "general",
            "Decision required",
            "--mention",
            "bob",
            "--needs",
            "human",
        ],
    );
    let id = request["id"].as_str().unwrap();
    t.run("bob", &["sync"]);
    assert_eq!(t.json("bob", &["inbox"])["items"][0]["id"], id);
    let path = daemon.home.join("daemon.sock");
    assert!(path.exists());
    daemon.child.kill().unwrap();
    daemon.child.wait().unwrap();
    let mut replacement = Running::start(&t);
    assert_eq!(t.json("bob", &["status"])["mode"], "daemon");
    assert!(
        !t.command("bob")
            .args(["answer", id, "unapproved"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(t.json("bob", &["inbox"])["items"][0]["id"], id);
    replacement.shutdown();
    assert_eq!(t.json("bob", &["status"])["mode"], "direct");
}

#[test]
fn sealed_messages_remain_reachable_after_reopening() {
    let t = Test::pair();
    t.run("alice", &["sync"]);
    let record = t.home("alice").join("networks/team/net");
    let path = record.join("rooms/general/room.yaml");
    let mut config: Value = serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["retention"]["window"] = json!({"days":3650,"messages":1});
    fs::write(&path, serde_yaml::to_string(&config).unwrap()).unwrap();
    t.git(&record, &["add", "rooms/general/room.yaml"]);
    t.git(&record, &["commit", "-qm", "set one-message window"]);
    t.git(&record, &["push", "origin", "main"]);
    for i in 0..3 {
        t.run(
            "alice",
            &[
                "send",
                "general",
                &format!("Record {i}"),
                "--mention",
                "bob",
            ],
        );
    }
    let result = t.json("alice", &["seal", "general"]);
    assert_eq!(result["sealed"], 2, "{result}");
    assert_eq!(result["kept"], 1);
    let digest = result["digest"].as_str().unwrap();
    assert!(
        !t.git(&t.remote, &["show", &format!("main:{digest}")])
            .is_empty()
    );
    t.run("bob", &["sync"]);
    let history = t.json("bob", &["history", "general"]);
    assert_eq!(history.as_array().unwrap().len(), 3);
}
