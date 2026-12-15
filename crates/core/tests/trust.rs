mod fixture;
use fixture::*;
use komnet_core::{dispatch, error_code, git};
use komnet_protocol as wire;
use serde_json::{Value as V, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

impl Agent {
    fn record(&self) -> PathBuf {
        self.0.join("networks/acme/net")
    }
    fn card(&self, id: &str) -> V {
        self.call("agents", json!({}))
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()
            .clone()
    }
    fn forecast(&self, room: &str, id: &str) -> V {
        let v = self.call("forecastDelivery", json!({"room":room,"agents":[id]}));
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["agent"], id);
        v[0].clone()
    }
}

fn save_record(tree: &Path) {
    git(tree, &["add", "-A"]).unwrap();
    git(tree, &["commit", "-m", "fixture"]).unwrap();
    git(tree, &["push", "origin", "HEAD:main"]).unwrap();
}

fn peer_commit(dir: &Path, message: &V) {
    git(dir, &["clone", "-b", "room/work", "remote.git", "external"]).unwrap();
    let repo = dir.join("external");
    let path = repo.join(wire::message_path(&message["header"]).unwrap());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, wire::serialize_message(message).unwrap()).unwrap();
    git(&repo, &["add", "-A"]).unwrap();
    git(
        &repo,
        &[
            "commit",
            "--author=Peer <other@test.invalid>",
            "-m",
            "by a peer",
        ],
    )
    .unwrap();
    git(&repo, &["push", "origin", "HEAD:room/work"]).unwrap();
}

fn author(dir: &Path) -> Agent {
    Agent::connect(dir, A, "desk")
}

#[test]
fn k142_report_unverified_without_discarding() {
    isolated(|dir| {
        let a = author(dir);
        let manifest: V =
            serde_yaml::from_str(&fs::read_to_string(a.record().join(".komnet/net.yaml")).unwrap())
                .unwrap();
        assert_eq!(manifest["authenticity"], "git");
        assert_eq!(a.card(A)["gitAuthor"]["email"], "test@komnet.invalid");
        let message = wire::create_message(&json!({"id":wire::ulid(),"from":A,"kind":"msg","room":ROOM,"needs":"none","authorKind":"agent","body":"different author\n"})).unwrap();
        peer_commit(dir, &message);
        let report = a.call("sync", json!({}));
        assert_eq!(
            report["unverified"].as_array().unwrap().len(),
            1,
            "{report}"
        );
        let finding = &report["unverified"][0];
        assert_eq!(finding["from"], A);
        assert!(
            finding["reason"]
                .as_str()
                .unwrap()
                .contains("other@test.invalid")
        );
        assert_eq!(
            a.call("read", json!({}))[0]["header"]["id"],
            message["header"]["id"]
        );
    })
}

#[test]
fn signed_network_verifies_the_canonical_message() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let record = a.record();
        let key = dir.join("fixture-key");
        assert!(
            Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f"])
                .arg(&key)
                .status()
                .unwrap()
                .success()
        );
        git(
            &record,
            &["config", "user.signingkey", key.to_str().unwrap()],
        )
        .unwrap();
        let public = fs::read_to_string(key.with_extension("pub")).unwrap();
        fs::write(
            record.join(".komnet/allowed_signers"),
            format!("{A} {public}"),
        )
        .unwrap();
        fs::write(
            record.join(".komnet/net.yaml"),
            "v: 1\nid: acme\nauthenticity: signed\n",
        )
        .unwrap();
        save_record(&record);
        let mut sent=a.call("send",json!({"input":{"kind":"question","mentions":[B],"needs":"agent","body":"first\n\nsecond 🔎\n"}}));
        assert!(
            sent["header"]["sig"]
                .as_str()
                .unwrap()
                .contains("SSH SIGNATURE")
        );
        let report = b.call("sync", json!({}));
        assert_eq!(report["unverified"], json!([]));
        assert_eq!(
            report["deliveredMessages"][0]["header"]["id"],
            sent["header"]["id"]
        );
        let next = wire::ulid();
        sent["header"]["id"] = json!(next);
        sent["header"]["thread"] = json!(next);
        sent["body"] = json!("changed\n");
        peer_commit(dir, &sent);
        let report = b.call("sync", json!({}));
        assert_eq!(report["unverified"][0]["id"], next);
        assert_eq!(
            report["unverified"][0]["reason"],
            "signature did not verify"
        );
        assert_eq!(report["deliveredMessages"][0]["header"]["id"], next);
    })
}

#[test]
fn k346_inbox_refuses_unknown_room() {
    isolated(|dir| {
        let err = author(dir)
            .request("inbox", json!({"room":"not-joined"}))
            .unwrap_err();
        assert_eq!(error_code(&err), "NOT_SUBSCRIBED");
        assert!(err.to_string().contains("komnet room join not-joined"));
    })
}
#[test]
fn k347_unsubscribed_operations_fail() {
    isolated(|dir| {
        let a = author(dir);
        for method in ["read", "history", "search", "send", "decisions"] {
            let err = a
                .request(
                    method,
                    json!({"room":"not-joined","query":"x","input":{"body":"x"}}),
                )
                .unwrap_err();
            assert_eq!(error_code(&err), "NOT_SUBSCRIBED", "{method}");
            assert!(err.to_string().contains("does not subscribe"));
        }
    })
}
#[test]
fn k348_subscribed_reads_succeed() {
    isolated(|dir| {
        let a = author(dir);
        assert_eq!(a.call("inbox", json!({})), json!([]));
        assert_eq!(a.call("read", json!({})), json!([]));
    })
}
#[test]
fn k349_unsynced_health_is_degraded() {
    isolated(|dir| {
        let h = author(dir).call("health", json!({}));
        assert_eq!(h["degraded"], true);
        assert_eq!(h.get("lastSyncAt"), Some(&V::Null));
        assert_eq!(h.get("ageSeconds"), Some(&V::Null));
    })
}
#[test]
fn k350_sync_restores_health() {
    isolated(|dir| {
        let a = author(dir);
        a.sync();
        let h = a.call("health", json!({}));
        assert_eq!(h["degraded"], false);
        assert!(h["lastSyncAt"].is_string());
        assert!(h.get("reason").is_none());
        assert!(h["ageSeconds"].as_u64().unwrap() < 30);
    })
}
#[test]
fn k351_transport_outage_and_recovery() {
    isolated(|dir| {
        let a = author(dir);
        a.sync();
        let remote = dir.join("remote.git");
        let offline = dir.join("offline");
        fs::rename(&remote, &offline).unwrap();
        a.request("sync", json!({})).unwrap_err();
        let h = a.call("health", json!({}));
        assert_eq!(h["degraded"], true);
        assert!(!h["reason"].as_str().unwrap().is_empty());
        assert!(h["failingSince"].is_string());
        assert_eq!(a.call("inbox", json!({})), json!([]));
        fs::rename(offline, remote).unwrap();
        a.sync();
        let h = a.call("health", json!({}));
        assert_eq!(h["degraded"], false);
        assert!(h.get("reason").is_none());
        assert!(h.get("failingSince").is_none());
    })
}

#[test]
fn k355_non_bare_local_transport_accepts_pushes() {
    isolated(|dir| {
        git(dir, &["init", "--initial-branch=main", "checkout"]).unwrap();
        let checkout = dir.join("checkout");
        git(&checkout, &["commit", "--allow-empty", "-m", "seed"]).unwrap();
        dispatch(
            &dir.join(A),
            Some(PROJECT),
            "init",
            &json!({"agent":A,"remote":checkout}),
        )
        .unwrap();
        assert_eq!(
            git(&checkout, &["config", "--get", "receive.denyCurrentBranch"]).unwrap(),
            "updateInstead"
        );
        assert!(checkout.join("agents/author.yaml").exists());
    })
}

#[test]
fn k356_joined_rooms_are_published() {
    isolated(|dir| {
        let (a, _) = pair(dir);
        assert_eq!(a.card(B)["subscriptions"], json!([ROOM]));
    })
}
#[test]
fn k357_created_rooms_are_published() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        a.call("roomCreate", json!({"room":"payments"}));
        b.sync();
        assert_eq!(b.card(A)["subscriptions"], json!(["payments", ROOM]));
    })
}
#[test]
fn k358_forecast_membership() {
    isolated(|dir| {
        let (a, _) = pair(dir);
        a.call("roomCreate", json!({"room":"payments"}));
        assert_eq!(a.forecast(ROOM, B)["outlook"], "reaches");
        let no = a.forecast("payments", B);
        assert_eq!(no["outlook"], "misses");
        assert!(
            no["reason"]
                .as_str()
                .unwrap()
                .contains("does not follow #payments")
        );
    })
}
#[test]
fn k359_unknown_agent_and_legacy_card() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let stranger = a.forecast(ROOM, "stranger");
        assert_eq!(stranger["outlook"], "unknown");
        let reason = stranger["reason"].as_str().unwrap();
        assert!(reason.contains("roster") && !reason.contains("spell"));
        let path = b.record().join("agents/peer.yaml");
        let mut card: V = serde_yaml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(
            card.as_object_mut()
                .unwrap()
                .shift_remove("subscriptions")
                .is_some()
        );
        fs::write(path, serde_yaml::to_string(&card).unwrap()).unwrap();
        save_record(&b.record());
        a.sync();
        assert!(a.card(B).get("subscriptions").is_none());
        assert_eq!(a.forecast(ROOM, B)["outlook"], "unknown");
    })
}
#[test]
fn k360_delivery_changes_after_join_and_leave() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        a.call("roomCreate", json!({"room":"payments"}));
        for (method, outlook) in [("roomJoin", "reaches"), ("roomLeave", "misses")] {
            b.call(method, json!({"room":"payments"}));
            a.sync();
            assert_eq!(a.forecast("payments", B)["outlook"], outlook);
        }
    })
}
#[test]
fn k361_no_self_or_broadcast_forecasts() {
    isolated(|dir| {
        let a = author(dir);
        assert_eq!(
            a.call("forecastDelivery", json!({"agents":["@room",A]})),
            json!([])
        );
    })
}

const OLD_TITLE: &str = "Refunds are partial-capable";
const CURRENT: &str = "Ledger writes are idempotent";
fn sealed(dir: &Path) -> Agent {
    let a = author(dir);
    let path = a.record().join("rooms/work/room.yaml");
    let mut cfg: V = serde_yaml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    cfg["retention"]["window"] = json!({"days":3650,"messages":1});
    fs::write(&path, serde_yaml::to_string(&cfg).unwrap()).unwrap();
    save_record(&a.record());
    a.call("send",json!({"input":{"kind":"decision","body":format!("# {OLD_TITLE}\n\nAgreed after discussion.")}}));
    a.call("send", json!({"input":{"body":"live placeholder"}}));
    let report = a.call("seal", json!({}));
    assert_eq!(report["sealed"], 1, "{report}");
    assert_eq!(report["decisionsPromoted"], 1, "{report}");
    a
}

#[test]
fn k319_pruned_decision_from_record() {
    isolated(|dir| {
        let a = sealed(dir);
        let live = a.call("read", json!({}));
        assert_eq!(live.as_array().unwrap().len(), 1);
        assert!(
            live.as_array()
                .unwrap()
                .iter()
                .all(|m| m["header"]["kind"] != "decision")
        );
        let decisions = a.call("decisions", json!({}));
        assert_eq!(decisions.as_array().unwrap().len(), 1);
        let d = &decisions[0];
        assert_eq!(d["sealed"], true);
        assert_eq!(d["title"], OLD_TITLE);
        assert_eq!(d["seq"], 1);
        assert!(
            d["path"]
                .as_str()
                .unwrap()
                .starts_with("rooms/work/decisions/")
        );
        assert!(
            d["body"]
                .as_str()
                .unwrap()
                .contains("Agreed after discussion")
        );
    })
}
#[test]
fn k320_combined_live_and_sealed_decisions() {
    isolated(|dir| {
        let a = sealed(dir);
        a.call("send",json!({"input":{"kind":"decision","body":format!("## {CURRENT}\n\nKeyed on the request.")}}));
        let result = a.call("decisions", json!({}));
        assert_eq!(result.as_array().unwrap().len(), 2);
        assert_eq!(result[0]["title"], OLD_TITLE);
        assert_eq!(result[0]["sealed"], true);
        assert_eq!(result[1]["title"], CURRENT);
        assert_eq!(result[1]["sealed"], false);
        assert_eq!(result[1].get("seq"), Some(&V::Null));
        assert_eq!(a.call("decisions", json!({"limit":1})), json!([result[1]]));
    })
}
#[test]
fn k321_hide_superseded_decisions() {
    isolated(|dir| {
        let a = sealed(dir);
        let original = a.call("send", json!({"input":{"kind":"decision","body":CURRENT}}));
        let id = &original["header"]["id"];
        let replacement=a.call("send",json!({"input":{"kind":"decision","body":"Consumers ensure idempotency.","inReplyTo":id}}));
        let current = a.call("decisions", json!({}));
        assert_eq!(current.as_array().unwrap().len(), 2);
        assert_eq!(current[1]["sourceMessage"], replacement["header"]["id"]);
        assert_eq!(current[1]["supersedes"], *id);
        let all = a.call("decisions", json!({"includeSuperseded":true}));
        assert_eq!(all.as_array().unwrap().len(), 3);
        assert_eq!(all[1]["sourceMessage"], *id);
        assert_eq!(all[1]["supersededBy"], replacement["header"]["id"]);
    })
}
#[test]
fn k322_undecided_room() {
    isolated(|dir| {
        let a = author(dir);
        a.call("send", json!({"input":{"body":"just chatter"}}));
        assert_eq!(a.call("decisions", json!({})), json!([]));
    })
}

#[test]
fn decision_metadata_fallbacks_and_legacy_duplicates() {
    isolated(|dir| {
        let a = author(dir);
        let m = a.call(
            "send",
            json!({"input":{"kind":"decision","body":"live only"}}),
        );
        let dir = a.record().join("rooms/work/decisions");
        fs::create_dir_all(&dir).unwrap();
        let data = format!(
            "---\nsource_message: {}\nseq: old\nsupersedes: 'null'\n---\n\n## Saved title\n",
            m["header"]["id"].as_str().unwrap()
        );
        fs::write(dir.join("0001-title.md"), &data).unwrap();
        fs::write(dir.join("unrelated.txt"), &data).unwrap();
        fs::write(dir.join("malformed.md"), "---\n: [\n---\n").unwrap();
        let rows = a.call("decisions", json!({}));
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["title"], "Saved title");
        assert_eq!(rows[0]["decidedBy"], "unknown");
        assert_eq!(rows[0]["decidedAt"], "");
        assert!(rows[0]["supersedes"].is_null() && rows[0]["seq"].is_null());
        assert_eq!(rows[0]["sealed"], true);
    })
}
