mod fixture;
use fixture::*;
use komnet_core::{Network, git};
use serde_json::{Value as V, json};
use std::fs;

fn send(a: &Agent, body: &str) -> V {
    a.call("send", json!({"input":{"body":body,"mentions":[B]}}))["header"]["id"].take()
}

#[test]
fn detached_room_refuses_send_and_answer() {
    isolated(|dir| check_room_writes(dir, &["switch", "--detach"]));
}

#[test]
fn wrong_branch_refuses_send_and_answer() {
    isolated(|dir| check_room_writes(dir, &["switch", "-c", "unrelated"]));
}

fn check_room_writes(dir: &std::path::Path, switch: &[&str]) {
    let (a, b) = pair(dir);
    let question = send(&a, "Please reply");
    b.sync();
    let tree = b.0.join("networks").join(PROJECT).join("rooms").join(ROOM);
    let remote = dir.join("remote.git");
    let head = git(&remote, &["rev-parse", "room/work"]).unwrap();
    git(&tree, switch).unwrap();
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]).unwrap(), head);
    let pending = || b.call("inbox", json!({"preview":true}));
    assert_eq!(pending()[0]["id"], question);
    let sent = b.request(
        "send",
        json!({"input":{"body":"Hello","mentions":[A]},"includeEvidence":true}),
    );
    let answer = json!({"messageId":question,"body":"Done","includeEvidence":true});
    let replied = b.request("answer", answer.clone());
    assert!(
        sent.is_err() && replied.is_err(),
        "send={sent:?}, answer={replied:?}, pending={:?}",
        pending()
    );
    for result in [sent, replied] {
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains("room/work") && error.contains("HEAD"),
            "{error}"
        );
    }
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]).unwrap(), head);
    assert_eq!(git(&tree, &["status", "--porcelain"]).unwrap(), "");
    assert_eq!(git(&remote, &["rev-parse", "room/work"]).unwrap(), head);
    assert_eq!(pending()[0]["id"], question);
    git(&tree, &["switch", "room/work"]).unwrap();
    let reply = b.call("answer", answer);
    assert_eq!(reply["evidence"]["publication"], "pushed");
    assert_eq!(pending(), json!([]));
    a.sync();
    assert_eq!(
        a.call("inbox", json!({"preview":true}))[0]["id"],
        reply["header"]["id"]
    );
}

#[test]
fn missing_worktree_keeps_the_named_outbox_visible_and_sync_restores_it() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let remote = dir.join("remote.git");
        let offline = dir.join("offline");
        fs::rename(&remote, &offline).unwrap();
        let id = send(&a, "Rebuild from the branch");
        let queued = a.call("outbox", json!({}));
        assert_eq!(queued[0]["ahead"], 1);
        let network = a.0.join("networks").join(PROJECT);
        let tree = network.join("rooms").join(ROOM);
        let store = network.join("git");
        let head = git(&tree, &["rev-parse", "HEAD"]).unwrap();
        git(&store, &["worktree", "remove", tree.to_str().unwrap()]).unwrap();
        assert!(!tree.exists());
        assert_eq!(
            git(
                &store,
                &[
                    "rev-list",
                    "--count",
                    "refs/remotes/origin/room/work..refs/heads/room/work"
                ]
            )
            .unwrap(),
            "1"
        );
        let visible = a.call("outbox", json!({}));
        assert!(!tree.exists());
        fs::rename(&offline, &remote).unwrap();
        let error = a.request("roomLeave", json!({})).unwrap_err();
        assert!(error.to_string().contains("komnet sync"), "{error:#}");
        assert_eq!(visible, queued);
        assert!(!tree.exists());
        assert_eq!(
            a.call("sync", json!({}))["drained"],
            json!([{"roomId":ROOM,"pushed":1}])
        );
        assert_eq!(git(&remote, &["rev-parse", "room/work"]).unwrap(), head);
        assert_eq!(a.call("outbox", json!({})), json!([]));
        assert_eq!(a.call("roomLeave", json!({}))["left"], ROOM);
        b.sync();
        assert_eq!(b.call("inbox", json!({"preview":true}))[0]["id"], id);
    });
}

#[test]
fn detached_worktree_cannot_mask_unpublished_commits_or_be_discarded() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let remote = dir.join("remote.git");
        let offline = dir.join("offline");
        fs::rename(&remote, &offline).unwrap();
        let id = send(&a, "Retain the named branch");
        fs::rename(&offline, &remote).unwrap();
        let tree = a.0.join("networks").join(PROJECT).join("rooms").join(ROOM);
        git(
            &tree,
            &["switch", "--detach", "refs/remotes/origin/room/work"],
        )
        .unwrap();
        let visible = a.call("outbox", json!({}));
        let error = a.request("roomLeave", json!({})).unwrap_err();
        assert!(error.to_string().contains("detached"), "{error:#}");
        assert_eq!(visible[0]["ahead"], 1);
        assert!(a.request("sync", json!({})).is_err());
        git(&tree, &["switch", "room/work"]).unwrap();
        a.sync();
        b.sync();
        assert_eq!(b.call("inbox", json!({"preview":true}))[0]["id"], id);
        git(&tree, &["switch", "--detach"]).unwrap();
        assert!(a.request("roomLeave", json!({})).is_err());
        assert!(tree.join(".git").is_file());
    });
}

#[test]
fn stale_sender_cannot_recreate_an_invisible_outbox_after_leave() {
    isolated(|dir| {
        let (a, _) = pair(dir);
        let mut stale = Network::open(&a.0, Some(PROJECT)).unwrap();
        a.call("roomLeave", json!({}));
        fs::rename(dir.join("remote.git"), dir.join("offline")).unwrap();
        let error = stale
            .call(
                "send",
                &json!({"room":ROOM,"input":{"body":"After leave","mentions":[B]}}),
            )
            .unwrap_err();
        assert_eq!(komnet_core::error_code(&error), "NOT_SUBSCRIBED");
        assert_eq!(a.call("rooms", json!({}))[0]["materialized"], false);
    });
}

#[test]
fn stale_sync_cannot_restore_an_unsubscribed_inbox() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        a.call("roomCreate", json!({"room":"other"}));
        b.call("roomJoin", json!({"room":"other"}));
        let mut stale = Network::open(&b.0, Some(PROJECT)).unwrap();
        b.call("roomLeave", json!({}));
        send(&a, "While away");
        let other = a.call(
            "send",
            json!({"room":"other","input":{"body":"Still joined","mentions":[B]}}),
        );
        let report = stale.call("sync", &json!({})).unwrap();
        assert_eq!(report["delivered"], 1);
        let inbox = b.call("inbox", json!({"room":null,"preview":true}));
        assert_eq!(inbox.as_array().unwrap().len(), 1);
        assert_eq!(inbox[0]["id"], other["header"]["id"]);
    });
}

#[test]
fn leave_refuses_unpublished_commits_until_sync_delivers_them() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let remote = dir.join("remote.git");
        let offline = dir.join("offline");
        fs::rename(&remote, &offline).unwrap();
        let id = send(&a, "Queued offline");
        let queued = a.call("outbox", json!({}));
        assert_eq!(queued[0]["ahead"], 1);
        let config = fs::read(a.0.join("config.yaml")).unwrap();
        let before = a.call("status", json!({}));
        let error = a.request("roomLeave", json!({})).unwrap_err();
        assert!(error.to_string().contains("komnet sync"), "{error:#}");
        assert_eq!(fs::read(a.0.join("config.yaml")).unwrap(), config);
        assert_eq!(a.call("outbox", json!({})), queued);
        let after = a.call("status", json!({}));
        assert_eq!(after["heads"], before["heads"]);
        assert_eq!(after["queued"], 1);
        fs::rename(&offline, &remote).unwrap();
        assert_eq!(
            a.call("sync", json!({}))["drained"],
            json!([{"roomId":ROOM,"pushed":1}])
        );
        assert_eq!(a.call("roomLeave", json!({}))["left"], ROOM);
        assert_eq!(b.call("sync", json!({}))["delivered"], 1);
        assert_eq!(b.call("inbox", json!({"preview":true}))[0]["id"], id);
    });
}

#[test]
fn rejoin_restores_completion_and_replies_without_redelivering_them() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let done = send(&a, "Handled separately");
        let answered = send(&a, "Please reply");
        b.sync();
        assert_eq!(
            b.call("inboxComplete", json!({"messageId":done}))["changed"],
            true
        );
        b.call("answer", json!({"messageId":answered,"body":"Done"}));
        let completed = || b.call("inbox", json!({"processedOnly":true,"preview":true}));
        let before = completed();
        assert_eq!(before.as_array().unwrap().len(), 2);
        b.call("roomLeave", json!({}));
        assert_eq!(
            b.call("inbox", json!({"room":null,"includeProcessed":true})),
            json!([])
        );
        let new = send(&a, "Arrived while away");
        b.call("roomJoin", json!({}));
        let staged = b.0.join("inbox").join(B);
        let backup = b.0.join("inbox-backup");
        fs::rename(&staged, &backup).unwrap();
        fs::write(&staged, "simulate a staging failure").unwrap();
        assert!(b.request("sync", json!({})).is_err());
        fs::remove_file(&staged).unwrap();
        fs::rename(backup, staged).unwrap();
        let report = b.call("sync", json!({}));
        assert_eq!(report["delivered"], 1, "{report}");
        assert_eq!(report["deliveredMessages"][0]["header"]["id"], new);
        assert_eq!(completed(), before);
        assert_eq!(
            b.call("inboxReopen", json!({"messageId":done}))["changed"],
            true
        );
        b.call("roomLeave", json!({}));
        b.call("roomJoin", json!({}));
        b.sync();
        let pending = b.call("inbox", json!({"preview":true}));
        assert_eq!(pending[0]["id"], done);
        assert_eq!(pending[1]["id"], new);
        assert_eq!(completed()[0]["id"], answered);
    });
}
