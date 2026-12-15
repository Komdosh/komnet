#![cfg(unix)] // Uses executable shell fixtures and Unix permissions.
mod fixture;
use fixture::*;
use komnet_core::{Network, error_code, git};
use komnet_protocol::{is_ulid, message_path};
use serde_json::{Value as V, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
impl Agent {
    fn net(&self) -> Network {
        Network::open(&self.0, Some(PROJECT)).unwrap()
    }
    fn tree(&self) -> PathBuf {
        self.0.join("networks/acme/rooms/work")
    }
    fn record(&self) -> PathBuf {
        self.0.join("networks/acme/net")
    }
    fn send(&self, body: &str) -> V {
        self.call("send", json!({"input":{"body":body,"mentions":["@room"]}}))
    }
    fn inbox(&self) -> V {
        self.call("inbox", json!({"preview":true}))
    }
    fn hello(&self) -> V {
        self.call(
            "handshake",
            json!({"input":{"room":ROOM,"note":"Open a link"}}),
        )
    }
    fn ack(&self, id: &V) -> V {
        self.call("handshake", ack_input(id))
    }
    fn signal(&self) -> V {
        self.call(
            "send",
            json!({"input":{"body":"signal","needs":"agent","mentions":["machine:desk"]}}),
        )
    }
    fn write_card(&self) -> V {
        self.call("announce", json!({"status":"live","session":"window"}))
    }
    fn block_commits(&self) {
        let hook = self.0.join("networks/acme/git/hooks/pre-commit");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o700)).unwrap();
    }
}
fn ack_input(id: &V) -> V {
    json!({"input":{"ackTo":id}})
}
fn author(dir: &Path) -> Agent {
    Agent::connect(dir, A, "desk")
}
fn trio(dir: &Path) -> (Agent, Agent, Agent) {
    let a = author(dir);
    let b = Agent::connect(dir, B, "desk");
    let c = Agent::connect(dir, "third", "box");
    a.sync();
    b.sync();
    c.sync();
    (a, b, c)
}
fn head(tree: &Path) -> String {
    git(tree, &["rev-parse", "HEAD"]).unwrap()
}
fn queue(dir: &Path, count: usize) -> Agent {
    let a = author(dir);
    fs::rename(dir.join("remote.git"), dir.join("away")).unwrap();
    for i in 0..count {
        let m = a.send(&format!("message {i}"));
        assert!(is_ulid(m["header"]["id"].as_str().unwrap()));
        assert!(a.tree().join(message_path(&m["header"]).unwrap()).is_file());
    }
    fs::rename(dir.join("away"), dir.join("remote.git")).unwrap();
    a
}
fn verify(dir: &Path) -> Vec<String> {
    Agent::connect(dir, "reader", "mobile")
        .call("read", json!({}))
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap().trim().to_owned())
        .collect()
}
fn staging(tree: &Path) {
    fs::write(tree.join("stray"), "debris").unwrap();
    git(tree, &["add", "--", "stray"]).unwrap();
}
fn check_stage(tree: &Path) {
    assert_eq!(
        git(tree, &["diff", "--cached", "--name-only"]).unwrap(),
        "stray"
    );
    assert!(git(tree, &["show", "HEAD:stray"]).is_err())
}
fn locked(dir: &Path) -> PathBuf {
    git(dir, &["init", "--quiet", "-b", "main"]).unwrap();
    fs::write(dir.join("file"), "file").unwrap();
    let lock = dir.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    lock
}

#[test]
fn k154_room_heads() {
    isolated(|dir| {
        let a = author(dir);
        let n = a.net();
        let remote = n.remote_heads().unwrap();
        assert_eq!(remote["room/work"], head(&a.tree()));
        assert_eq!(remote.keys().filter(|x| x.starts_with("room/")).count(), 1);
    });
}
#[test]
fn k155_snapshot() {
    isolated(|dir| {
        let a = author(dir);
        let remote = a.net().remote_heads().unwrap();
        assert_eq!(remote["main"], head(&a.record()));
        assert_eq!(remote["room/work"], head(&a.tree()));
    });
}
#[test]
fn k156_converge() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        assert_eq!(head(&a.tree()), head(&b.tree()));
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for x in [&a, &b] {
                let gate = &barrier;
                scope.spawn(move || {
                    gate.wait();
                    x.send("racing");
                });
            }
        });
        for x in [&a, &b] {
            x.sync();
            assert_eq!(x.inbox().as_array().unwrap().len(), 1);
            assert_eq!(x.call("read", json!({})).as_array().unwrap().len(), 2);
        }
        assert_eq!(head(&a.tree()), head(&b.tree()));
    });
}
#[test]
fn k157_only_messages() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        staging(&a.tree());
        git(&a.tree(), &["commit", "-m", "unrelated"]).unwrap();
        let m = a.send("a");
        let report = b.call("sync", json!({}));
        assert_eq!(report["recorded"], 1);
        assert_eq!(
            report["deliveredMessages"][0]["header"]["id"],
            m["header"]["id"]
        );
    });
}
#[test]
fn k158_anomaly() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let m = a.send("original");
        b.sync();
        let path = message_path(&m["header"]).unwrap();
        fs::write(a.tree().join(&path), "overwritten").unwrap();
        git(&a.tree(), &["commit", "-am", "modification"]).unwrap();
        git(&a.tree(), &["push", "origin", "room/work"]).unwrap();
        let r = b.call("sync", json!({}));
        assert_eq!(r["anomalies"], json!([{"path":path,"status":"modified"}]));
        assert_eq!(r["delivered"], 0);
        assert_eq!(b.inbox()[0]["body"], "original");
    });
}
#[test]
fn k159_exclusive() {
    isolated(|dir| {
        let a = author(dir);
        let m = a.send("original");
        let path = message_path(&m["header"]).unwrap();
        let old = head(&a.tree());
        assert!(
            komnet_core::write_transport_file(&a.tree(), &path, "edit", "not allowed", true)
                .is_err()
        );
        assert_eq!(head(&a.tree()), old);
        assert_eq!(a.call("read", json!({}))[0]["body"], "original\n");
    });
}
#[test]
fn k160_order() {
    isolated(|dir| {
        let a = author(dir);
        let x = a.send("thread");
        let id = &x["header"]["id"];
        let y = a.call("send", json!({"input":{"body":"reply","inReplyTo":id}}));
        let log = a.call("read", json!({}));
        assert_eq!(log[0]["header"]["id"], *id);
        assert_eq!(log[1]["header"]["id"], y["header"]["id"]);
        assert_eq!(log[1]["header"]["thread"], *id);
    });
}
#[test]
fn k161_empty() {
    isolated(|dir| {
        assert_eq!(author(dir).call("read", json!({})), json!([]));
    });
}
#[test]
fn k184_no_retired_keys() {
    isolated(|dir| {
        let a = author(dir);
        let doc = fs::read_to_string(a.record().join("rooms/work/room.yaml")).unwrap();
        assert!(doc.contains("reply_budget: 6"));
        assert!(!doc.contains("decisions_require_human"));
    });
}
#[test]
fn k185_legacy_policy() {
    isolated(|dir| {
        let a = author(dir);
        fs::write(
            a.record().join("rooms/work/room.yaml"),
            "id: work\npolicy:\n  decisions_require_human: true\n  reply_budget: 7\n",
        )
        .unwrap();
        assert_eq!(
            a.call("roomShow", json!({}))["policy"],
            json!({"replyBudget":7})
        );
    });
}
#[test]
fn k186_common_store() {
    isolated(|dir| {
        let a = author(dir);
        for tree in [a.record(), a.tree()] {
            let p = git(
                &tree,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .unwrap();
            assert_eq!(
                fs::canonicalize(p).unwrap(),
                a.0.join("networks/acme/git").canonicalize().unwrap()
            );
        }
    });
}
#[test]
fn k187_unsafe_room() {
    isolated(|dir| {
        let a = author(dir);
        assert!(
            a.net()
                .call("roomCreate", &json!({"room":"../../escape"}))
                .is_err()
        );
        assert!(!a.0.join("networks/escape").exists());
    });
}
#[test]
fn k196_handshake() {
    isolated(|dir| {
        let (a, _) = pair(dir);
        let h = a.hello();
        assert_eq!(h["role"], "open");
        assert_eq!(h["synced"], true);
        assert_eq!(h["peers"][0]["id"], B);
        assert_eq!(h["addressed"], json!(["@room"]));
        assert!(
            h["message"]["body"]
                .as_str()
                .unwrap()
                .contains("Open a link")
        );
        assert_eq!(h["presencePublished"], true);
    });
}
#[test]
fn k197_handshake_tags() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let h = a.hello();
        b.sync();
        let row = &b.inbox()[0];
        assert_eq!(row["id"], h["message"]["header"]["id"]);
        assert_eq!(row["tags"], json!(["handshake"]));
    });
}
#[test]
fn k198_ack() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let h = a.hello();
        b.sync();
        let reply = b.ack(&h["message"]["header"]["id"]);
        assert_eq!(reply["role"], "ack");
        assert_eq!(reply["thread"], h["thread"]);
        assert_eq!(reply["addressed"], json!([A]));
        assert_eq!(b.inbox(), json!([]));
    });
}
#[test]
fn k199_return() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let h = a.hello();
        b.sync();
        let ack = b.ack(&h["message"]["header"]["id"]);
        a.sync();
        let row = &a.call("inbox", json!({"thread":h["thread"],"preview":true}))[0];
        assert_eq!(row["id"], ack["message"]["header"]["id"]);
        assert_eq!(row["tags"], json!(["handshake-ack"]));
    });
}
#[test]
fn k200_no_loop() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let h = a.hello();
        b.sync();
        let ack = b.ack(&h["message"]["header"]["id"]);
        a.sync();
        assert!(
            a.request("handshake", ack_input(&ack["message"]["header"]["id"]))
                .unwrap_err()
                .to_string()
                .contains("not an open handshake")
        );
    });
}
#[test]
fn k201_human() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let h=a.call("send",json!({"input":{"body":"Confirm","kind":"question","needs":"human","tags":["handshake"],"mentions":[B]}}));
        b.sync();
        assert!(
            b.request("handshake", ack_input(&h["header"]["id"]))
                .unwrap_err()
                .to_string()
                .contains("needs: human")
        );
        assert_eq!(b.inbox()[0]["id"], h["header"]["id"]);
    });
}
#[test]
fn k202_missing() {
    isolated(|dir| {
        let a = author(dir);
        assert!(
            a.request("handshake", json!({"input":{}}))
                .unwrap_err()
                .to_string()
                .contains("handshake needs")
        );
    });
}
#[test]
fn k224_groups() {
    isolated(|dir| {
        let (a, _, _) = trio(dir);
        let rows = a.call("machines", json!({}));
        assert_eq!(rows[0]["id"], "desk");
        assert_eq!(rows[0]["self"], true);
        assert_eq!(rows[0]["agents"].as_array().unwrap().len(), 2);
        assert_eq!(rows[1]["id"], "box");
    });
}
#[test]
fn k225_peers() {
    isolated(|dir| {
        let (a, _, _) = trio(dir);
        let rows = a.call("peers", json!({}));
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["id"], B);
    });
}
#[test]
fn k226_machine() {
    isolated(|dir| {
        let (a, b, c) = trio(dir);
        let m = c.signal();
        for peer in [a, b] {
            peer.sync();
            assert_eq!(peer.inbox()[0]["id"], m["header"]["id"]);
        }
    });
}
#[test]
fn k227_exclude() {
    isolated(|dir| {
        let (a, b, c) = trio(dir);
        let m = a.signal();
        b.sync();
        c.sync();
        assert_eq!(b.inbox()[0]["id"], m["header"]["id"]);
        assert_eq!(c.inbox(), json!([]));
    });
}
#[test]
fn k228_forecast() {
    isolated(|dir| {
        let (_, _, c) = trio(dir);
        let r = c.call("forecastDelivery", json!({"agents":["machine:desk"]}));
        assert_eq!(r.as_array().unwrap().len(), 2);
        assert_eq!(r[0]["agent"], A);
        assert_eq!(r[1]["agent"], B);
        assert!(
            r.as_array()
                .unwrap()
                .iter()
                .all(|v| v["outlook"] == "reaches")
        );
    });
}
#[test]
fn k229_unknown() {
    isolated(|dir| {
        let a = author(dir);
        let r = a.call("forecastDelivery", json!({"agents":["machine:missing"]}));
        assert_eq!(r[0]["outlook"], "unknown");
        assert!(r[0]["reason"].as_str().unwrap().contains("no agent"));
    });
}
#[test]
fn k230_shared() {
    isolated(|dir| {
        let (a, b, _) = trio(dir);
        let x = a.call("machineRoom", json!({}));
        assert_eq!(x["created"], true);
        b.sync();
        let y = b.call("machineRoom", json!({}));
        assert_eq!(x["room"], y["room"]);
        assert_eq!(y["created"], false);
        assert_eq!(y["joined"], true);
    });
}
#[test]
fn k231_live_peers() {
    isolated(|dir| {
        let (a, b, _) = trio(dir);
        b.write_card();
        a.sync();
        assert_eq!(a.call("status", json!({}))["machine"]["livePeers"], 1);
    });
}
#[test]
fn k234_durable() {
    isolated(|dir| {
        let a = queue(dir, 1);
        assert_eq!(git(&a.tree(), &["status", "--porcelain"]).unwrap(), "");
        assert_eq!(a.call("read", json!({}))[0]["body"], "message 0\n");
    });
}
#[test]
fn k235_queued() {
    isolated(|dir| {
        let a = queue(dir, 1);
        let q = a.call("outbox", json!({}));
        assert_eq!(q[0]["ahead"], 1);
        assert_eq!(q[0]["roomId"], ROOM);
        assert_eq!(a.call("status", json!({}))["queued"], 1);
    });
}
#[test]
fn k236_restart() {
    isolated(|dir| {
        let a = queue(dir, 1);
        drop(a);
        let reopened = Agent(dir.join(A));
        assert_eq!(
            reopened.net().call("outbox", &json!({})).unwrap()[0]["ahead"],
            1
        );
    });
}
#[test]
fn k237_ordered() {
    isolated(|dir| {
        let a = queue(dir, 3);
        assert_eq!(a.call("outbox", json!({}))[0]["ahead"], 3);
        for (i, m) in a
            .call("read", json!({}))
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            assert_eq!(m["body"], format!("message {i}\n"));
        }
    });
}
#[test]
fn k238_drain() {
    isolated(|dir| {
        let a = queue(dir, 3);
        assert_eq!(a.call("sync", json!({}))["drained"][0]["pushed"], 3);
        assert_eq!(a.call("outbox", json!({})), json!([]));
        assert_eq!(verify(dir), ["message 0", "message 1", "message 2"]);
    });
}
#[test]
fn k239_once() {
    isolated(|dir| {
        let a = queue(dir, 3);
        a.sync();
        assert_eq!(a.call("sync", json!({}))["drained"], json!([]));
        assert_eq!(verify(dir).len(), 3);
    });
}
#[test]
fn k240_refused() {
    isolated(|dir| {
        let a = author(dir);
        let err = a
            .request("send", json!({"input":{"body":"key AKIAIOSFODNN7EXAMPLE"}}))
            .unwrap_err();
        assert_eq!(error_code(&err), "SECRET_DETECTED");
        assert_eq!(a.call("outbox", json!({})), json!([]));
    });
}
#[test]
fn k324_old_lock() {
    isolated(|dir| {
        let p = locked(dir);
        fs::File::open(&p)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        git(dir, &["add", "--", "file"]).unwrap();
        assert!(!p.exists());
        assert_eq!(
            git(dir, &["diff", "--cached", "--name-only"]).unwrap(),
            "file"
        );
    });
}
#[test]
fn k325_fresh_lock() {
    isolated(|dir| {
        let p = locked(dir);
        assert!(git(dir, &["add", "--", "file"]).is_err());
        assert!(p.exists());
    });
}
#[test]
fn k329_card_rollback() {
    isolated(|dir| {
        let a = author(dir);
        let before = head(&a.record());
        a.block_commits();
        assert!(a.request("announce", json!({"status":"live"})).is_err());
        assert_eq!(head(&a.record()), before);
        assert_eq!(git(&a.record(), &["status", "--porcelain"]).unwrap(), "");
    });
}
#[test]
fn k330_message_rollback() {
    isolated(|dir| {
        let a = author(dir);
        let before = head(&a.tree());
        a.block_commits();
        assert!(a.request("send", json!({"input":{"body":"fail"}})).is_err());
        assert_eq!(head(&a.tree()), before);
        assert_eq!(a.call("read", json!({})), json!([]));
        assert_eq!(git(&a.tree(), &["status", "--porcelain"]).unwrap(), "");
    });
}
#[test]
fn k333_staged_message() {
    isolated(|dir| {
        let a = author(dir);
        staging(&a.tree());
        a.send("ok");
        check_stage(&a.tree());
    });
}
#[test]
fn k334_staged_card() {
    isolated(|dir| {
        let a = author(dir);
        staging(&a.record());
        a.write_card();
        check_stage(&a.record());
    });
}

#[test]
fn interrupted_init_does_not_redirect_a_new_identity() {
    isolated(|dir| {
        let first = dir.join("remote.git");
        let second = dir.join("other.git");
        git(
            dir,
            &["init", "--bare", "--initial-branch=main", "other.git"],
        )
        .unwrap();
        let home = dir.join("pending");
        let parent = home.join("networks/acme");
        fs::create_dir_all(&parent).unwrap();
        git(
            &parent,
            &["clone", "--bare", first.to_str().unwrap(), "git"],
        )
        .unwrap();
        let result = komnet_core::dispatch(
            &home,
            Some(PROJECT),
            "init",
            &json!({"remote":second,"agent":A}),
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("different transport")
        );
        assert!(!home.join("config.yaml").exists());
        for repo in [first, second] {
            assert_eq!(git(&repo, &["for-each-ref"]).unwrap(), "");
        }
    });
}
