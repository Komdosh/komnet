mod common;
use common::*;

#[test]
fn offline_demo_isolated_from_existing_config_and_transport() {
    let t = Test::new();
    let before = t.git(&t.remote, &["for-each-ref"]);
    let mut cli = t.command("untouched");
    #[cfg(unix)]
    {
        // Keep the runner's supported Git even when the editor has no shell PATH.
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("git"))
            .find(|bin| bin.is_file())
            .unwrap();
        cli.env("KOMNET_GIT", git).env("PATH", "/nonexistent");
    }
    let command = cli
        .env("KOMNET_AGENT", "missing")
        .env("GIT_DIR", &t.remote)
        .args(["demo", "--json"])
        .output()
        .unwrap();
    let demo = parse(&checked(command, 0));
    assert!(demo["question"]["id"].is_string());
    assert_eq!(demo["question"]["id"], demo["answer"]["inReplyTo"]);
    assert_eq!(demo["trace"]["id"], demo["question"]["id"]);
    assert_eq!(demo["trace"]["recipients"][0]["answered"], true);
    assert_eq!(demo["trace"]["recipients"][0]["read"], true);
    assert!(!t.home("untouched").exists());
    assert_eq!(before, t.git(&t.remote, &["for-each-ref"]));
    assert!(!std::fs::read_dir(t.root.path()).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("komnet-demo-")
    }));
}

#[test]
fn discover_peer_follow_question_and_measure_reply() {
    let t = Test::pair();
    t.run(
        "bob",
        &[
            "profile",
            "update",
            "--role",
            "Payments owner",
            "--capability",
            "Refunds",
        ],
    );
    let peer = t.json("alice", &["who", "payments refunds"]);
    assert_eq!(peer[0]["id"], "bob");
    assert_eq!(peer[0]["sharedRooms"][0], "general");
    assert!(
        t.run("alice", &["who", "refunds"])
            .contains("Payments owner")
    );
    let q = t.json(
        "alice",
        &["ask", "general", "Is retry safe?", "--mention", "bob"],
    );
    let id = q["id"].as_str().unwrap();
    assert_eq!(
        t.json("alice", &["waiting", "--limit", "1"])["entries"][0]["id"],
        id
    );
    assert!(t.run("alice", &["waiting"]).contains("Is retry safe?"));
    t.run("bob", &["answer", id, "Yes"]);
    assert_eq!(t.json("alice", &["waiting"])["total"], 0);
    let stats = t.json("alice", &["stats", "--since", "7d"]);
    assert_eq!(stats["answered"], 1);
    assert!(stats["medianResponseMs"].is_number());
    assert!(t.run("alice", &["stats"]).contains("1 answered"));
}
