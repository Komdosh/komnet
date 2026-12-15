mod fixture;
use fixture::*;
use komnet_core::{Network, error_code, git};
use serde_json::{Value as V, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
impl Agent {
    fn net(&self) -> Network {
        Network::open(&self.0, Some(PROJECT)).unwrap()
    }
    fn record(&self) -> PathBuf {
        self.0.join("networks/acme/net")
    }
    fn revision(&self) -> String {
        git(&self.record(), &["rev-parse", "HEAD"]).unwrap()
    }
    fn assign(&self) -> V {
        self.call(
            "taskCreate",
            json!({"input":{"title":"Assessment","definition":"List decisions."}}),
        )
    }
    fn take(&self, id: &V) -> anyhow::Result<V> {
        self.request("taskClaim", json!({"taskId":id,"body":"Taking it."}))
    }
    fn policy(&self, mode: &str) {
        fs::write(
            self.0.join("policy.yaml"),
            format!("v: 1\napprovals:\n  inboundWork: {mode}\n"),
        )
        .unwrap();
    }
    fn grant(&self, kind: &str, id: &V) {
        self.call("approve", json!({"kind":kind,"id":id}));
    }
    fn send(&self) -> V {
        self.call(
            "send",
            json!({"input":{"body":"question","mentions":[B],"kind":"question","needs":"agent"}}),
        )
    }
    fn note(&self, root: &V) -> anyhow::Result<V> {
        self.request(
            "send",
            json!({"input":{"body":"discussion","inReplyTo":root["header"]["id"]}}),
        )
    }
    fn read(&self) -> V {
        self.call("inbox", json!({}))
    }
    fn receipts(&self) -> V {
        self.call("receipts", json!({}))
    }
}
fn author(dir: &Path) -> Agent {
    Agent::connect(dir, A, "desk")
}
fn delegated(dir: &Path) -> (Agent, Agent, V) {
    let (a, b) = pair(dir);
    let id = a.assign()["header"]["task"]["id"].clone();
    b.sync();
    (a, b, id)
}
fn review(dir: &Path, state: &str) -> (Agent, V) {
    let (a, b) = pair(dir);
    let id=a.call("reviewRequest",json!({"input":{"reviewer":B,"repo":"github.com/acme/payments","baseRev":"1".repeat(40),"headRev":"2".repeat(40),"summary":"Check the totals."}}))["header"]["review"]["id"].clone();
    b.sync();
    (
        b,
        json!({"reviewId":id,"input":{"state":state,"body":"Review status"}}),
    )
}
fn inbox(dir: &Path) -> (Agent, Agent, V) {
    let (a, b) = pair(dir);
    let m = a.send();
    b.sync();
    (a, b, m["header"]["id"].clone())
}
fn other(a: &Agent, target: &str) -> V {
    let mut n = a.net();
    n.call("roomCreate", &json!({"room":"other"})).unwrap();
    n.call(
        "send",
        &json!({"room":"other","input":{"body":"other","mentions":[target]}}),
    )
    .unwrap()
}
fn profile() -> V {
    json!({"input":{"role":"Payments engineer","mission":"Help ship refunds.","currentFocus":"Tracing refunds","workspace":"github.com/acme/payments","canHelpWith":["Rust"]},"environment":{"client":"mcp","platform":"darwin","architecture":"arm64"}})
}

#[test]
fn k251_remote_task() {
    isolated(|dir| {
        let (_, b, id) = delegated(dir);
        let e = b.take(&id).unwrap_err();
        assert_eq!(error_code(&e), "APPROVAL_REQUIRED");
        assert!(e.to_string().contains("komnet task approve work"));
        assert!(e.to_string().contains(A));
    });
}
#[test]
fn k252_specific() {
    isolated(|dir| {
        let (a, b, id) = delegated(dir);
        let second = a.assign();
        b.sync();
        b.grant("task", &id);
        assert_eq!(b.take(&id).unwrap()["header"]["task"]["assignee"], B);
        assert!(b.take(&second["header"]["task"]["id"]).is_err());
        assert!(
            a.call("approvals", json!({}))
                .as_array()
                .unwrap()
                .is_empty()
        );
    });
}
#[test]
fn k253_own_task() {
    isolated(|dir| {
        let a = author(dir);
        let task = a.assign();
        assert_eq!(
            a.take(&task["header"]["task"]["id"]).unwrap()["header"]["task"]["assignee"],
            A
        );
    });
}
#[test]
fn k254_local() {
    isolated(|dir| {
        let (_, b, id) = delegated(dir);
        fs::write(
            b.0.join("policy.yaml"),
            "approvals: {localAgents: [author]}",
        )
        .unwrap();
        assert_eq!(b.take(&id).unwrap()["header"]["task"]["assignee"], B);
    });
}
#[test]
fn k255_modes() {
    isolated(|dir| {
        let (_, b, id) = delegated(dir);
        b.policy("never");
        b.take(&id).unwrap();
        b.policy("always");
        let own = b.assign();
        assert_eq!(
            error_code(&b.take(&own["header"]["task"]["id"]).unwrap_err()),
            "APPROVAL_REQUIRED"
        );
    });
}
#[test]
fn k256_reload() {
    isolated(|dir| {
        let (a, b, id) = delegated(dir);
        let second = a.assign();
        b.sync();
        let mut n = b.net();
        b.policy("never");
        n.call("taskClaim", &json!({"room":ROOM,"taskId":id,"body":"Take"}))
            .unwrap();
        b.policy("always");
        let e = n
            .call(
                "taskClaim",
                &json!({"room":ROOM,"taskId":second["header"]["task"]["id"],"body":"Take"}),
            )
            .unwrap_err();
        assert_eq!(error_code(&e), "APPROVAL_REQUIRED");
    });
}
#[test]
fn k257_revoke() {
    isolated(|dir| {
        let (_, b, id) = delegated(dir);
        b.grant("task", &id);
        for revoked in [true, false] {
            assert_eq!(
                b.call("approveRevoke", json!({"kind":"task","id":id}))["revoked"],
                revoked
            )
        }
        assert!(b.take(&id).is_err());
    });
}
#[test]
fn k258_corrupt() {
    isolated(|dir| {
        let (_, b, id) = delegated(dir);
        b.grant("task", &id);
        assert_eq!(b.call("approvals", json!({}))[0]["id"], id);
        fs::write(b.0.join("networks/acme/approvals.json"), "{broken").unwrap();
        assert_eq!(error_code(&b.take(&id).unwrap_err()), "APPROVAL_REQUIRED");
    });
}
#[test]
fn k259_review() {
    isolated(|dir| {
        let (b, q) = review(dir, "claimed");
        let e = b.request("reviewUpdate", q.clone()).unwrap_err();
        assert_eq!(error_code(&e), "APPROVAL_REQUIRED");
        assert!(e.to_string().contains("komnet review approve work"));
        b.grant("review", &q["reviewId"]);
        assert_eq!(
            b.call("reviewUpdate", q)["header"]["review"]["state"],
            "claimed"
        );
    });
}
#[test]
fn k260_report() {
    isolated(|dir| {
        let (b, q) = review(dir, "reported");
        assert_eq!(
            b.call("reviewUpdate", q)["header"]["review"]["state"],
            "reported"
        );
    });
}
#[test]
fn k274_skills() {
    isolated(|dir| {
        let a = author(dir);
        a.call(
            "announce",
            json!({"status":"away","expertise":["rust"],"speaksFor":["engine"]}),
        );
        a.call("announce", json!({"status":"live"}));
        let c = &a.call("agents", json!({}))[0];
        assert_eq!(c["expertise"], json!(["rust"]));
        assert_eq!(c["speaksFor"], json!(["engine"]));
        assert_eq!(c["presence"]["status"], "live");
    });
}
#[test]
fn k275_no_chatter() {
    isolated(|dir| {
        let a = author(dir);
        let p = json!({"status":"live","session":"window"});
        assert_eq!(a.call("announce", p.clone())["published"], true);
        let before = a.revision();
        assert_eq!(a.call("announce", p)["published"], false);
        assert_eq!(a.revision(), before);
    });
}
#[test]
fn k276_record_outbox() {
    isolated(|dir| {
        let a = author(dir);
        a.call("announce", json!({"status":"live"}));
        let remote = dir.join("remote.git");
        let offline = dir.join("away");
        fs::rename(&remote, &offline).unwrap();
        assert!(a.request("announce", json!({"status":"away"})).is_err());
        fs::rename(&offline, &remote).unwrap();
        a.sync();
        let doc = git(&remote, &["show", "main:agents/author.yaml"]).unwrap();
        assert!(doc.contains("status: away"));
        assert_eq!(a.revision(), git(&remote, &["rev-parse", "main"]).unwrap());
    });
}
#[test]
fn k277_handoff_reset() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let mut m = a.send();
        let root = m["header"]["id"].clone();
        for _ in 1..5 {
            m = a.note(&m).unwrap();
            assert_eq!(m["header"]["needs"], "none");
        }
        let e = a.note(&m).unwrap_err();
        assert_eq!(error_code(&e), "REPLY_BUDGET_EXCEEDED");
        assert!(e.to_string().contains("Do not open a new thread"));
        let log = a.call("read", json!({}));
        assert_eq!(log.as_array().unwrap().len(), 5);
        assert!(
            log.as_array()
                .unwrap()
                .iter()
                .all(|m| m["header"]["needs"] != "human")
        );
        b.sync();
        let reply = b.call("answerHuman", json!({"messageId":root,"body":"Proceed"}));
        a.sync();
        let resumed = a.note(&reply).unwrap();
        assert_eq!(resumed["header"]["thread"], root);
        assert_eq!(resumed["header"]["needs"], "none");
    });
}
#[test]
fn k278_active_task() {
    isolated(|dir| {
        let a = author(dir);
        let mut m = a.assign();
        let id = m["header"]["task"]["id"].clone();
        a.take(&id).unwrap();
        let update = |action: &str| {
            a.call(
                "taskUpdate",
                json!({"taskId":id,"input":{"action":action,"body":"update"}}),
            )
        };
        update("started");
        for _ in 0..9 {
            m = a.note(&m).unwrap();
            assert_eq!(m["header"]["needs"], "none");
        }
        update("completed");
        assert_eq!(
            error_code(&a.note(&m).unwrap_err()),
            "REPLY_BUDGET_EXCEEDED"
        );
    });
}
#[test]
fn k279_ordinary() {
    isolated(|dir| {
        let a = author(dir);
        let mut n = a.net();
        n.call("roomCreate", &json!({"room":"normal"})).unwrap();
        let mut last = V::Null;
        for _ in 0..6 {
            let m = n
                .call(
                    "send",
                    &json!({"room":"normal","input":{"body":"Discussion","inReplyTo":last}}),
                )
                .unwrap();
            last = m["header"]["id"].clone();
            assert_eq!(m["header"]["needs"], "none");
        }
    });
}
#[test]
fn k280_markdown() {
    isolated(|dir| {
        let a = author(dir);
        let r = a.call("profileUpdate", profile());
        let doc = fs::read_to_string(a.record().join("rooms/komnet/profiles/author.md")).unwrap();
        assert!(doc.starts_with("---\nv: 1"));
        assert!(doc.contains("> Payments engineer"));
        assert!(doc.contains("## Can help with"));
        assert_eq!(a.call("profileGet", json!({})), r["profile"]);
        assert_eq!(r["profile"]["canHelpWith"], json!(["Rust"]));
    });
}
#[test]
fn k281_profile_noop() {
    isolated(|dir| {
        let a = author(dir);
        assert_eq!(a.call("profileUpdate", profile())["published"], true);
        let head = a.revision();
        assert_eq!(a.call("profileUpdate", profile())["published"], false);
        assert_eq!(head, a.revision());
        assert_eq!(a.call("agents", json!({}))[0]["role"], "Payments engineer");
        assert_eq!(
            a.call("profileGet", json!({}))["environment"]["workspace"],
            "github.com/acme/payments"
        );
    });
}
#[test]
fn k282_reject_profile() {
    isolated(|dir| {
        let a = author(dir);
        let head = a.revision();
        for p in [
            json!({"workspace":"/Users/someone/private"}),
            json!({"currentFocus":"AKIAIOSFODNN7EXAMPLE"}),
        ] {
            assert!(a.request("profileUpdate", json!({"input":p})).is_err());
        }
        assert_eq!(head, a.revision());
    });
}
#[test]
fn k283_no_receipt() {
    isolated(|dir| {
        let (_, b, id) = inbox(dir);
        assert_eq!(b.call("inbox", json!({"preview":true}))[0]["id"], id);
        assert_eq!(b.receipts(), json!([]));
    });
}
#[test]
fn k284_read_pending() {
    isolated(|dir| {
        let (_, b, id) = inbox(dir);
        b.read();
        assert_eq!(b.receipts()[0]["readIds"], json!([id]));
        assert_eq!(b.read()[0]["id"], id);
    });
}
#[test]
fn k285_complete_no_read() {
    isolated(|dir| {
        let (_, b, id) = inbox(dir);
        b.read();
        let before = b.receipts();
        assert_eq!(
            b.call("inboxComplete", json!({"messageId":id}))["changed"],
            true
        );
        assert_eq!(b.read(), json!([]));
        assert_eq!(b.receipts(), before);
    });
}
#[test]
fn k286_receipt_noop() {
    isolated(|dir| {
        let (_, b, _) = inbox(dir);
        b.read();
        let rev = b.revision();
        b.read();
        assert_eq!(b.revision(), rev);
    });
}
#[test]
fn k287_advance() {
    isolated(|dir| {
        let (a, b, id) = inbox(dir);
        b.read();
        let second = a.send();
        b.sync();
        b.read();
        let r = &b.receipts()[0];
        assert_eq!(r["readThrough"], second["header"]["id"]);
        assert_eq!(r["readIds"], json!([id, second["header"]["id"]]));
    });
}
#[test]
fn k288_legacy() {
    isolated(|dir| {
        let (a, _, id) = inbox(dir);
        let path = a.record().join("rooms/work/receipts/peer.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path,json!({"v":1,"agent":B,"room":ROOM,"read_through":id,"count":1,"updated_at":"2026-01-01T00:00:00.000Z"}).to_string()).unwrap();
        let r = &a.call("trace", json!({"messageId":id}))["recipients"][0];
        assert_eq!(r["roomReadThrough"], id);
        assert_eq!(r["read"], false);
    });
}
#[test]
fn k289_discover() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let m = other(&a, B);
        let found = b.call("mentions", json!({}));
        assert_eq!(found[0]["id"], m["header"]["id"]);
        assert_eq!(found[0]["room"], "other");
        assert_eq!(b.call("status", json!({}))["subscriptions"], json!([ROOM]));
    });
}
#[test]
fn k290_self_subscribed() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        a.send();
        other(&b, B);
        b.net().call("roomLeave", &json!({"room":"other"})).unwrap();
        assert_eq!(b.call("mentions", json!({})), json!([]));
    });
}
#[test]
fn k291_not_addressed() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        other(&a, "other-agent");
        assert_eq!(b.call("mentions", json!({})), json!([]));
    });
}
#[test]
fn k292_wait_match() {
    isolated(|dir| {
        let (_, b, id) = inbox(dir);
        let result = b.call("waitInbox", json!({"query":{"thread":id}}));
        assert_eq!(result["items"][0]["id"], id);
        assert_eq!(result["timedOut"], false);
        assert_eq!(result["waitedMs"], 0);
    });
}
#[test]
fn k293_timeout() {
    isolated(|dir| {
        let a = author(dir);
        let r = a.call("waitInbox", json!({"query":{"timeoutMs":1}}));
        assert_eq!(r["items"], json!([]));
        assert_eq!(r["timedOut"], true);
        assert_eq!(r["waitedMs"], 1000);
    });
}
#[test]
fn wait_publishes_exact_receipt_before_return() {
    isolated(|dir| {
        let (a, b, id) = inbox(dir);
        let row = b.call("waitInbox", json!({"query":{"thread":id}}));
        assert_eq!(row["items"][0]["id"], id);
        a.sync();
        let trace = a.call("trace", json!({"messageId":id}));
        assert_eq!(trace["recipients"][0]["agent"], B);
        assert_eq!(trace["recipients"][0]["read"], true);
        assert_eq!(b.call("inbox", json!({"preview":true}))[0]["id"], id);
    });
}
