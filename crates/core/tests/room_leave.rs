mod fixture;
use fixture::*;
use komnet_core::Network;
use serde_json::{Value as V, json};
use std::fs;

fn send(a: &Agent, body: &str) -> V {
    a.call("send", json!({"input":{"body":body,"mentions":[B]}}))["header"]["id"].take()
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
