mod fixture;
use fixture::*;
use komnet_core::error_code;
use serde_json::{Value as V, json};
use std::fs;

const RESOURCE: &str = "core/social/graph";

impl Agent {
    fn allow_peer(&self) {
        fs::write(
            self.0.join("policy.yaml"),
            "v: 1\napprovals:\n  inboundWork: never\n",
        )
        .unwrap();
    }
    fn offer(&self, target: Option<&str>) -> V {
        let mut input = json!({"title":"Carry the ledger","definition":"Migrate all rows.","staleAfterSeconds":3600});
        if let Some(target) = target {
            input["target"] = json!(target)
        }
        self.call("taskCreate", json!({"input":input}))
    }
    fn claim(&self, id: &V) -> V {
        self.call("taskClaim", json!({"taskId":id,"body":"Taking it."}))
    }
    fn update(&self, id: &V, action: &str) -> V {
        self.call(
            "taskUpdate",
            json!({"taskId":id,"input":{"action":action,"body":action}}),
        )
    }
    fn review(&self) -> V {
        self.call(
            "reviewRequest",
            json!({"input":{
                "reviewer":B,"repo":"github.com/acme/payments","baseRev":"1".repeat(40),
                "headRev":"2".repeat(40),"scope":["src/refunds"],"summary":"Review the ledger."
            }}),
        )
    }
    fn review_update(&self, id: &V, state: &str) -> V {
        self.call(
            "reviewUpdate",
            json!({"reviewId":id,"input":{"state":state,"body":state}}),
        )
    }
}

#[test]
fn k146_claim_convergence() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let params = json!({"resource":RESOURCE,"ttlSeconds":600,"note":"assembling :graph:boot"});
        let first = a.call("claim", params.clone());
        assert_eq!(first["granted"], true);
        assert_eq!(first["status"]["holder"], A);
        let second = b.call("claim", params);
        assert_eq!(second["granted"], false);
        assert_eq!(second["status"]["holder"], A);
        assert_eq!(second["status"]["note"], "assembling :graph:boot");
        assert_eq!(a.call("claims", json!({})), b.call("claims", json!({})));
    })
}
#[test]
fn k147_release_acquire() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let params = json!({"resource":RESOURCE});
        assert_eq!(a.call("claim", params.clone())["granted"], true);
        assert_eq!(a.call("claimRelease", params.clone())["released"], true);
        assert_eq!(b.call("claims", json!({})), json!([]));
        let second = b.call("claim", params);
        assert_eq!(second["granted"], true);
        assert_eq!(second["status"]["holder"], B);
    })
}
#[test]
fn k148_cannot_release_peer() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let params = json!({"resource":RESOURCE});
        assert_eq!(b.call("claim", params.clone())["granted"], true);
        a.sync();
        assert_eq!(a.call("claimRelease", params)["released"], false);
        assert_eq!(b.call("claims", json!({}))[0]["holder"], B);
    })
}
#[test]
fn k149_resource_spelling() {
    isolated(|dir| {
        let a = Agent::connect(dir, A, "desk");
        for resource in ["Core Social Graph", "../escape"] {
            assert!(
                a.request("claim", json!({"resource":resource}))
                    .unwrap_err()
                    .to_string()
                    .contains("not a usable")
            );
        }
        for ttl in [29, 86401] {
            assert!(
                a.request("claim", json!({"resource":RESOURCE,"ttlSeconds":ttl}))
                    .unwrap_err()
                    .to_string()
                    .contains("claim_ttl_seconds")
            );
        }
        assert_eq!(a.call("claims", json!({})), json!([]));
    })
}

#[test]
fn k232_machine_offer() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let c = Agent::connect(dir, "third", "desk");
        for agent in [&a, &b, &c] {
            agent.allow_peer();
            agent.sync()
        }
        let created = b.offer(Some("machine:desk"));
        let id = &created["header"]["task"]["id"];
        assert_eq!(created["header"]["task"]["target"], "machine:desk");
        for agent in [&a, &c] {
            agent.sync();
            assert_eq!(
                agent.call("agenda", json!({"includeUnclaimed":true}))["entries"][0]["relation"],
                "offered"
            )
        }
        assert_eq!(
            b.call("agenda", json!({}))["entries"][0]["relation"],
            "created"
        );
        c.claim(id);
        a.sync();
        let err = a
            .request("taskClaim", json!({"taskId":id,"body":"Me too"}))
            .unwrap_err();
        assert!(
            err.to_string().contains("already claimed by third"),
            "{err}"
        );
        let status = c.call("tasks", json!({}));
        assert_eq!(status[0]["task"]["assignee"], "third");
        assert_eq!(status[0]["task"]["assigneeMachine"], "desk");
        assert_eq!(status[0]["task"]["target"], "machine:desk");
    })
}
#[test]
fn k233_wrong_machine_claim() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let c = Agent::connect(dir, "third", "desk");
        b.allow_peer();
        c.allow_peer();
        let created = a.offer(Some("machine:desk"));
        let id = &created["header"]["task"]["id"];
        b.sync();
        let err = b
            .request("taskClaim", json!({"taskId":id,"body":"Mine"}))
            .unwrap_err();
        assert!(err.to_string().contains("not to this machine"), "{err}");
        assert_eq!(b.call("tasks", json!({}))[0]["task"]["state"], "open");
        c.sync();
        c.claim(id);
        assert_eq!(c.call("tasks", json!({}))[0]["task"]["assignee"], "third");
    })
}

#[test]
fn k295_review_lifecycle() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let request = a.review();
        let id = &request["header"]["review"]["id"];
        assert_eq!(request["header"]["needs"], "agent");
        assert_eq!(request["header"]["mentions"], json!([B]));
        assert_eq!(request["header"]["review"]["state"], "requested");
        b.sync();
        assert_eq!(b.call("reviews", json!({}))[0]["review"]["id"], *id);
        let report=b.call("reviewUpdate",json!({"reviewId":id,"input":{"state":"reported","body":"Found a race","refs":["github.com/acme/payments@rev:src/refunds"]}}));
        assert_eq!(report["header"]["needs"], "agent");
        assert_eq!(report["header"]["mentions"], json!([A]));
        assert_eq!(report["header"]["refs"].as_array().unwrap().len(), 1);
        a.sync();
        a.review_update(id, "discussing");
        let err = b
            .request(
                "reviewUpdate",
                json!({"reviewId":id,"input":{"state":"completed","body":"Done"}}),
            )
            .unwrap_err();
        assert!(err.to_string().contains("only review requester"), "{err}");
        let complete = a.review_update(id, "completed");
        assert_eq!(complete["header"]["needs"], "none");
        assert_eq!(
            a.call("reviews", json!({}))[0]["review"]["state"],
            "completed"
        );
    })
}
#[test]
fn k296_review_budget_refusal() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let request = a.review();
        let id = &request["header"]["review"]["id"];
        b.sync();
        b.review_update(id, "reported");
        for agent in [&a, &b, &a, &b, &a] {
            agent.sync();
            agent.review_update(id, "discussing");
        }
        b.sync();
        let prior = b.call("reviews", json!({}));
        let err = b
            .request(
                "reviewUpdate",
                json!({"reviewId":id,"input":{"state":"discussing","body":"one more"}}),
            )
            .unwrap_err();
        assert!(err.to_string().contains("reply budget"), "{err}");
        let after = b.call("reviews", json!({}));
        assert_eq!(after[0]["review"]["state"], "discussing");
        assert_eq!(prior, after);
    })
}

#[test]
fn k342_protect_current_task_when_sealing() {
    isolated(|dir| {
        let a = Agent::connect(dir, A, "desk");
        let eligible = a.call("send", json!({"input":{"body":"eligible for compaction"}}));
        let root = a.offer(None);
        let claim = a.claim(&root["header"]["task"]["id"]);
        assert_eq!(claim["header"]["needs"], "none");
        a.call("send", json!({"input":{"body":"newest message in window"}}));
        let config = a.0.join("networks/acme/net/rooms/work/room.yaml");
        let mut room: V = serde_yaml::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
        room["retention"]["window"]["messages"] = json!(1);
        fs::write(config, serde_yaml::to_string(&room).unwrap()).unwrap();
        let report = a.call("sealCheck", json!({}));
        assert_eq!(report["shouldSeal"], true, "{report}");
        let selected = report["toSeal"].as_array().unwrap();
        assert_eq!(selected.len(), 1, "{report}");
        assert_eq!(selected[0]["header"]["id"], eligible["header"]["id"]);
    })
}

#[test]
fn k344_task_escalation() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        b.allow_peer();
        let root = a.offer(None);
        let id = &root["header"]["task"]["id"];
        assert_eq!(root["header"]["needs"], "agent");
        assert_eq!(root["header"]["mentions"], json!(["@room"]));
        b.sync();
        let err=b.request("taskUpdate",json!({"taskId":id,"input":{"action":"refined","title":"bad\ntitle","body":"invalid"}})).unwrap_err();
        assert!(
            err.to_string()
                .contains("task_title must be one non-empty line")
        );
        let claim = b.claim(id);
        assert_eq!(claim["header"]["task"]["assignee"], B);
        assert!(
            claim["header"]["mentions"]
                .as_array()
                .unwrap()
                .contains(&json!("@room"))
        );
        b.update(id, "started");
        let err=b.request("taskUpdate",json!({"taskId":id,"input":{"action":"progressed","needsHuman":true,"body":"routine"}})).unwrap_err();
        assert!(err.to_string().contains("needs:human is allowed only"));
        assert_eq!(b.update(id, "blocked")["header"]["needs"], "agent");
        let stuck = b.call(
            "taskUpdate",
            json!({"taskId":id,"input":{"action":"stuck","needsHuman":true,"body":"critical"}}),
        );
        assert_eq!(stuck["header"]["needs"], "human");
        b.update(id, "started");
        b.update(id, "completed");
        a.sync();
        let status = a.call("tasks", json!({}));
        assert_eq!(status[0]["task"]["state"], "completed");
        assert_eq!(status[0]["task"]["assignee"], B);
        assert_eq!(status[0]["health"], "done");
    })
}

#[test]
fn k345_resume_and_interrupt() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        b.allow_peer();
        let root = a.offer(None);
        let id = &root["header"]["task"]["id"];
        b.sync();
        b.claim(id);
        b.update(id, "started");
        b.call("inboxComplete", json!({"messageId":root["header"]["id"]}));
        b.call(
            "taskUpdate",
            json!({"taskId":id,"input":{"action":"progressed","body":"next is batch four"}}),
        );
        a.sync();
        a.call("send",json!({"input":{"body":"Need index?","kind":"question","needs":"agent","mentions":[B],"thread":root["header"]["thread"],"inReplyTo":root["header"]["id"]}}));
        a.call(
            "send",
            json!({"input":{"body":"unrelated news","mentions":[B]}}),
        );
        b.sync();
        let resume = b.call("resume", json!({}));
        assert_eq!(resume.as_array().unwrap().len(), 1);
        assert_eq!(resume[0]["title"], "Carry the ledger");
        assert_eq!(resume[0]["room"], ROOM);
        assert_eq!(resume[0]["health"], "active");
        assert_eq!(resume[0]["last"]["action"], "progressed");
        assert_eq!(resume[0]["last"]["body"], "next is batch four\n");
        let status = b.call("status", json!({}));
        assert_eq!(status["tasks"]["inFlight"], 1);
        assert_eq!(status["attention"]["deferred"], 1);
        let interrupts = status["attention"]["interrupting"].as_array().unwrap();
        assert_eq!(interrupts.len(), 1);
        assert_eq!(interrupts[0]["reason"], "in-flight-thread");
        assert!(interrupts[0].get("body").is_none());
        assert_eq!(a.call("status", json!({}))["tasks"]["inFlight"], 0);
        b.update(id, "completed");
        assert_eq!(b.call("resume", json!({})), json!([]));
    })
}
#[test]
fn retarget_release_cancel_reopen_and_approval() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let root = a.offer(Some(A));
        let id = &root["header"]["task"]["id"];
        let retarget = |target: V| {
            a.call("taskUpdate",json!({"taskId":id,"input":{"action":"retargeted","target":target,"body":"retarget"}}))
        };
        assert!(retarget(V::Null)["header"]["task"].get("target").is_none());
        assert_eq!(retarget(json!(B))["header"]["task"]["target"], B);
        b.sync();
        let err = b
            .request("taskClaim", json!({"taskId":id,"body":"Take"}))
            .unwrap_err();
        assert_eq!(error_code(&err), "APPROVAL_REQUIRED");
        b.call("approve", json!({"id":id,"kind":"task"}));
        b.claim(id);
        let released = b.update(id, "released");
        assert!(released["header"]["task"].get("assignee").is_none());
        a.sync();
        a.update(id, "cancelled");
        a.update(id, "reopened");
        b.sync();
        b.claim(id);
        b.update(id, "started");
        let row = b.call("taskShow", json!({"taskId":id}));
        assert_eq!(row["task"]["state"], "in_progress");
        assert_eq!(row["invalidEvents"], json!([]));
    })
}
#[test]
fn competing_task_claims_converge_and_retain_evidence() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let c = Agent::connect(dir, "third", "third");
        b.allow_peer();
        c.allow_peer();
        let root = a.offer(None);
        let id = &root["header"]["task"]["id"];
        b.sync();
        c.sync();
        let barrier = std::sync::Barrier::new(2);
        let attempt = |agent: &Agent| {
            barrier.wait();
            agent.request("taskClaim", json!({"taskId":id,"body":"concurrent claim"}))
        };
        let outcomes = std::thread::scope(|scope| {
            let second = scope.spawn(|| attempt(&b));
            let third = attempt(&c);
            [second.join().unwrap(), third]
        });
        assert!(outcomes.iter().any(Result::is_ok));
        for e in outcomes.into_iter().filter_map(Result::err) {
            assert_eq!(error_code(&e), "INVALID_TASK_TRANSITION");
        }
        for agent in [&a, &b, &c] {
            agent.sync()
        }
        let winner = a.call("tasks", json!({}));
        assert_eq!(winner[0]["task"]["state"], "claimed");
        assert_eq!(winner[0]["invalidEvents"].as_array().unwrap().len(), 1);
        assert_eq!(winner, b.call("tasks", json!({})));
        assert_eq!(winner, c.call("tasks", json!({})));
    })
}
