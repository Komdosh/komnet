//! Compatibility checks spanning cache rebuilds, Git, delivery and read receipts.
mod fixture;
use fixture::*;
use komnet_core::git;
use komnet_protocol as wire;
use rusqlite::Connection;
use serde_json::{Value as V, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Barrier,
    thread,
};

impl Agent {
    fn network(&self) -> PathBuf {
        self.0.join("networks").join(PROJECT)
    }

    fn tree(&self) -> PathBuf {
        self.network().join("rooms").join(ROOM)
    }

    fn send(&self, recipient: &str, tag: &str, priority: &str) -> V {
        self.call(
            "send",
            json!({"input":{
                "body":format!("Message about {tag}"),
                "mentions":[recipient],"tags":[tag],"priority":priority
            }}),
        )
    }

    fn require_signatures(&self) {
        let tree = self.network().join("net");
        fs::write(
            tree.join(".komnet/net.yaml"),
            format!("v: 1\nid: {PROJECT}\nauthenticity: signed\n"),
        )
        .unwrap();
        git(&tree, &["add", ".komnet/net.yaml"]).unwrap();
        git(&tree, &["commit", "-m", "Require signed messages"]).unwrap();
        git(&tree, &["push", "origin", "main"]).unwrap();
    }
}

fn tip(tree: &Path) -> String {
    git(tree, &["rev-parse", "HEAD"]).unwrap()
}

fn path(message: &V) -> String {
    wire::message_path(&message["header"]).unwrap()
}

fn authored(body: &str) -> V {
    wire::create_message(&json!({
        "id":wire::ulid(),"from":A,"kind":"msg","room":ROOM,"needs":"none",
        "authorKind":"agent","body":body,"mentions":[B]
    }))
    .unwrap()
}

fn ids(rows: &V) -> Vec<&str> {
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect()
}

fn id(message: &V) -> &str {
    message["header"]["id"].as_str().unwrap()
}

#[test]
fn incompatible_cache_replays_live_messages_preserving_approval_and_unsent_commit() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let offer = a.call(
            "taskCreate",
            json!({"input":{
                "title":"Keep the record","definition":"Verify this decision.","target":B
            }}),
        );
        let item = id(&offer);
        b.sync();
        assert_eq!(ids(&b.call("inbox", json!({"preview":true}))), [item]);
        let grant = b.call(
            "approve",
            json!({
                "kind":"task","id":offer["header"]["task"]["id"],"note":"Local decision."
            }),
        );
        let approvals = b.network().join("approvals.json");
        let before = fs::read(&approvals).unwrap();
        assert_eq!(
            b.call("inboxComplete", json!({"messageId":item}))["changed"],
            true
        );
        assert!(ids(&b.call("inbox", json!({"preview":true}))).is_empty());

        let remote = dir.join("remote.git");
        let offline = dir.join("offline");
        fs::rename(&remote, &offline).unwrap();
        let reply = b.send(A, "queued", "normal");
        let unpublished = tip(&b.tree());
        assert_eq!(b.call("outbox", json!({}))[0]["ahead"], 1);
        let db = Connection::open(b.network().join("state.db")).unwrap();
        assert_eq!(
            db.execute("UPDATE meta SET value='2' WHERE key='schemaVersion'", [])
                .unwrap(),
            1
        );
        drop(db);

        assert_eq!(b.call("inbox", json!({"includeProcessed":true})), json!([]));
        assert_eq!(tip(&b.tree()), unpublished);
        assert_eq!(b.call("outbox", json!({}))[0]["ahead"], 1);
        assert_eq!(b.call("approvals", json!({})), json!([grant]));
        assert_eq!(fs::read(&approvals).unwrap(), before);
        fs::rename(&offline, &remote).unwrap();
        let replay = b.call("sync", json!({}));
        assert_eq!(replay["drained"], json!([{"roomId":ROOM,"pushed":1}]));
        assert_eq!(replay["delivered"], 1);
        assert_eq!(ids(&b.call("inbox", json!({"preview":true}))), [item]);
        assert_eq!(b.call("sync", json!({}))["delivered"], 0);
        assert_eq!(
            git(&remote, &["rev-parse", "room/work"]).unwrap(),
            unpublished
        );
        a.sync();
        assert_eq!(ids(&a.call("inbox", json!({"preview":true}))), [id(&reply)]);
        assert_eq!(fs::read(approvals).unwrap(), before);
    })
}

#[test]
fn missing_signing_key_does_not_commit_or_complete_a_reply() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let question = a.send(B, "request", "high");
        a.require_signatures();
        b.sync();
        let before = tip(&b.tree());
        let error = b
            .request(
                "answer",
                json!({"messageId":id(&question),"body":"Acknowledged"}),
            )
            .unwrap_err();
        assert!(
            error.to_string().contains("no SSH signing key"),
            "{error:#}"
        );
        assert_eq!(tip(&b.tree()), before);
        assert_eq!(b.call("outbox", json!({})), json!([]));
        assert_eq!(
            ids(&b.call("inbox", json!({"preview":true}))),
            [id(&question)]
        );
        assert!(
            git(&b.tree(), &["status", "--porcelain"])
                .unwrap()
                .is_empty()
        );
    })
}

#[test]
fn same_poll_refreshes_manifest_and_isolates_malformed_modified_and_deleted_messages() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let edited = a.send(B, "edited", "normal");
        let removed = a.send(B, "removed", "normal");
        b.sync();
        let tree = a.tree();
        let incoming = authored(&"New note.\n".repeat(90));
        let malformed = authored("Invalid message.\n");
        fs::write(tree.join(path(&edited)), "Edited in place").unwrap();
        fs::remove_file(tree.join(path(&removed))).unwrap();
        for (msg, data) in [
            (&incoming, wire::serialize_message(&incoming).unwrap()),
            (&malformed, "malformed".to_owned()),
        ] {
            let file = tree.join(path(msg));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, data).unwrap();
        }
        git(&tree, &["add", "-A"]).unwrap();
        git(&tree, &["commit", "-m", "Simulate a mixed remote update"]).unwrap();
        a.require_signatures();
        git(&tree, &["push", "origin", "room/work"]).unwrap();
        let report = b.call("sync", json!({}));
        assert_eq!(report["recorded"], 1, "{report}");
        assert_eq!(report["delivered"], 1);
        assert_eq!(id(&report["deliveredMessages"][0]), id(&incoming));
        assert_eq!(report["unverified"][0]["id"], id(&incoming));
        assert!(
            report["unverified"][0]["reason"]
                .as_str()
                .unwrap()
                .contains("no signature")
        );
        assert_eq!(report["unreadable"].as_array().unwrap().len(), 1);
        assert_eq!(report["unreadable"][0]["path"], path(&malformed));
        let changes = report["anomalies"].as_array().unwrap();
        assert_eq!(changes.len(), 2);
        for (msg, status) in [(&edited, "modified"), (&removed, "deleted")] {
            assert!(changes.contains(&json!({"path":path(msg),"status":status})));
            let retained = b.call("inbox", json!({"id":id(msg),"preview":true}));
            assert_eq!(
                retained[0]["body"],
                msg["body"].as_str().unwrap().trim_end()
            );
        }
        let repeated = b.call("sync", json!({}));
        for field in ["changed", "anomalies", "unreadable", "deliveredMessages"] {
            assert_eq!(repeated[field], json!([]));
        }
    })
}

#[test]
fn preview_sorts_by_priority_and_matches_tags_before_applying_the_limit() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let low = a.send(B, "wanted", "low");
        let high = a.send(B, "wanted", "high");
        let normal = a.send(B, "other", "normal");
        let blocking = a.send(B, "other", "blocking");
        b.sync();
        let all = b.call("inbox", json!({"preview":true}));
        assert_eq!(ids(&all), [id(&blocking), id(&high), id(&normal), id(&low)]);
        let limited = b.call("inbox", json!({"tag":"wanted","limit":1,"preview":true}));
        assert_eq!(ids(&limited), [id(&high)]);
        assert_eq!(b.call("receipts", json!({})), json!([]));
        assert_eq!(b.call("inbox", json!({"preview":true})), all);
        assert_eq!(b.call("inbox", json!({"processedOnly":true})), json!([]));
    })
}

#[test]
fn simultaneous_filtered_views_publish_the_exact_union_and_leave_items_pending() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let first = a.send(B, "alpha", "normal");
        let skipped = a.send(B, "other", "high");
        let last = a.send(B, "omega", "normal");
        b.sync();
        let gate = Barrier::new(2);
        let view = |tag: &str| {
            gate.wait();
            b.call("inbox", json!({"tag":tag}))
        };
        let (left, right) = thread::scope(|s| {
            let left = s.spawn(|| view("alpha"));
            let right = view("omega");
            (left.join().unwrap(), right)
        });
        assert_eq!(ids(&left), [id(&first)]);
        assert_eq!(ids(&right), [id(&last)]);
        let published: V = serde_json::from_str(
            &git(
                &dir.join("remote.git"),
                &["show", "main:rooms/work/receipts/peer.json"],
            )
            .unwrap(),
        )
        .unwrap();
        let mut expected = [id(&first), id(&last)];
        expected.sort_unstable();
        assert_eq!(published["read_ids"], json!(expected));
        assert_eq!(published["read_through"], expected[1]);
        assert_eq!(published["count"], 2);
        assert_eq!(ids(&b.call("inbox", json!({"preview":true}))).len(), 3);
        a.sync();
        for (m, read) in [(&first, true), (&last, true), (&skipped, false)] {
            let trace = a.call("trace", json!({"messageId":id(m)}));
            assert_eq!(trace["recipients"][0]["agent"], B);
            assert_eq!(trace["recipients"][0]["read"], read);
        }
    })
}

#[test]
fn history_since_uses_git_commit_time_before_tail_limit() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let tree = a.tree();
        let historical = authored("Historical note.\n");
        let file = tree.join(path(&historical));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, wire::serialize_message(&historical).unwrap()).unwrap();
        git(&tree, &["add", "-A"]).unwrap();
        let old = "2001-01-01T00:00:00Z";
        let result = Command::new("git")
            .current_dir(&tree)
            .env("GIT_AUTHOR_DATE", old)
            .env("GIT_COMMITTER_DATE", old)
            .args(["commit", "-m", "Old note with a newer message timestamp"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let recent = a.send(B, "recent", "normal");
        let latest = a.send(B, "latest", "normal");
        b.sync();
        let history = |q| {
            b.call("history", q)
                .as_array()
                .unwrap()
                .iter()
                .map(|m| id(m).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            history(json!({})),
            [id(&historical), id(&recent), id(&latest)]
        );
        let since = "2010-01-01T00:00:00Z";
        assert_eq!(history(json!({"since":since})), [id(&recent), id(&latest)]);
        assert_eq!(history(json!({"since":since,"limit":1})), [id(&latest)]);
    })
}
