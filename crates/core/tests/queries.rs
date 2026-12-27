mod fixture;
use fixture::*;
use serde_json::{Value as V, json};
use std::fs;

fn ask(a: &Agent, room: &str, needs: &str) -> V {
    a.call(
        "send",
        json!({"room":room,"input":{
            "body":"Check the ledger?", "kind":"question","needs":needs,"mentions":[B]
        }}),
    )["header"]["id"]
        .clone()
}

#[test]
fn waiting_keeps_exact_receipts_and_unpublished_questions() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let first = ask(&a, ROOM, "agent");
        let human = ask(&a, ROOM, "human");
        b.sync();
        assert_eq!(b.call("inbox", json!({"id":human}))[0]["id"], human);
        a.sync();
        let waiting = a.call("waiting", json!({}));
        assert_eq!(waiting["total"], 2);
        assert_eq!(waiting["health"]["degraded"], false);
        let entries = waiting["entries"].as_array().unwrap();
        assert_eq!(entries[0]["id"], first);
        assert_eq!(entries[0]["preview"], "Check the ledger?");
        assert_eq!(entries[0]["pushed"], true);
        assert_eq!(entries[0]["recipients"][0]["read"], false);
        assert_eq!(entries[0]["recipients"][0]["roomReadThrough"], human);
        assert_eq!(entries[1]["recipients"][0]["read"], true);
        assert_eq!(entries[1]["needs"], "human");
        assert!(entries[1]["ageMs"].is_u64());
        assert!(entries[1].get("body").is_none());
        let limited = a.call("waiting", json!({"limit":1}));
        assert_eq!(limited["total"], 2);
        assert_eq!(limited["entries"].as_array().unwrap().len(), 1);
        assert_eq!(limited["entries"][0]["id"], first);
        for bad in [json!(0), json!(201), json!(1.5), json!("2")] {
            assert!(a.request("waiting", json!({"limit":bad})).is_err());
        }

        b.call("answer", json!({"messageId":first,"body":"Confirmed"}));
        b.call(
            "send",
            json!({"input":{"kind":"answer","inReplyTo":human,"body":"Agent opinion"}}),
        );
        a.sync();
        assert_eq!(a.call("waiting", json!({}))["entries"][0]["id"], human);
        b.call(
            "answerHuman",
            json!({"messageId":human,"body":"Human relay"}),
        );
        a.sync();
        assert_eq!(a.call("waiting", json!({}))["total"], 0);

        fs::rename(dir.join("remote.git"), dir.join("away")).unwrap();
        let queued = ask(&a, ROOM, "agent");
        let pending = a.call("waiting", json!({}));
        assert_eq!(pending["entries"][0]["id"], queued);
        assert_eq!(pending["entries"][0]["queued"], true);
        assert_eq!(a.call("outbox", json!({}))[0]["ahead"], 1);
        fs::rename(dir.join("away"), dir.join("remote.git")).unwrap();
        a.sync();
        assert_eq!(a.call("waiting", json!({}))["entries"][0]["queued"], false);

        let store = a.0.join("networks/acme/git");
        komnet_core::git(
            &store,
            &["update-ref", "-d", "refs/remotes/origin/room/work"],
        )
        .unwrap();
        let unknown = a.call("waiting", json!({}));
        assert_eq!(unknown["entries"][0]["id"], queued);
        assert_eq!(unknown["entries"][0]["queued"], V::Null);
        assert_eq!(unknown["entries"][0]["pushed"], V::Null);
    });
}

#[test]
fn stats_cover_subscribed_rooms_and_current_task_state() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let empty = a.call("stats", json!({}));
        assert_eq!(empty["since"], "7d");
        assert_eq!(empty["questions"], 0);
        assert_eq!(empty["medianResponseMs"], V::Null);
        for bad in [
            json!("0d"),
            json!("-1d"),
            json!("1x"),
            json!(7),
            json!("💡"),
            json!("99999999999999999d"),
        ] {
            assert!(a.request("stats", json!({"since":bad})).is_err());
        }
        let first = ask(&a, ROOM, "agent");
        b.sync();
        b.call("answer", json!({"messageId":first,"body":"Confirmed"}));
        b.call(
            "send",
            json!({"input":{"body":"Second answer","kind":"answer","inReplyTo":first}}),
        );
        b.call(
            "send",
            json!({"input":{"body":"Change it?","kind":"question","needs":"agent","mentions":[A]}}),
        );
        a.sync();
        a.call(
            "send",
            json!({"input":{"body":"Keep the ledger.","kind":"decision"}}),
        );
        a.call("roomCreate", json!({"room":"side"}));
        let missed = ask(&a, "side", "agent");
        a.call(
            "send",
            json!({"room":"side","input":{"body":"Self reply","kind":"answer","inReplyTo":missed}}),
        );
        a.call(
            "send",
            json!({"room":"side","input":{"body":"A regular message","mentions":[B,"unknown"]}}),
        );
        a.call(
            "send",
            json!({"room":"side","input":{"body":"No published subscriptions","mentions":["unknown"]}}),
        );
        for action in ["completed", "blocked"] {
            let task = a.call(
                "taskCreate",
                json!({"input":{"title":"Ledger","definition":"Check it."}}),
            );
            let id = &task["header"]["task"]["id"];
            a.call("taskClaim", json!({"taskId":id,"body":"Taking it."}));
            for update in ["started", action] {
                a.call(
                    "taskUpdate",
                    json!({"taskId":id,"input":{"action":update,"body":update}}),
                );
            }
        }
        let waiting = a.call("waiting", json!({}));
        assert_eq!(waiting["total"], 1);
        assert_eq!(waiting["entries"][0]["id"], missed);
        assert_eq!(waiting["entries"][0]["recipients"][0]["routable"], "no");
        let stats = a.call("stats", json!({"since":"24h"}));
        assert_eq!(stats["scope"], "subscribed-live");
        assert_eq!(stats["questions"], 3);
        assert_eq!(stats["answered"], 1);
        assert_eq!(stats["unanswered"], 2);
        assert!(stats["medianResponseMs"].is_u64());
        assert_eq!(stats["estimatedSubscriptionMisses"], 2);
        assert_eq!(stats["tasksCompleted"], 1);
        assert_eq!(stats["tasksStalled"], 1);
        assert_eq!(stats["decisions"], 1);
        assert_eq!(stats["health"]["degraded"], false);
    });
}

#[test]
fn who_ranks_profile_matches_without_returning_the_local_agent() {
    isolated(|dir| {
        let (a, b) = pair(dir);
        let c = Agent::connect(dir, "third", "office");
        for agent in [&a, &b] {
            agent.call("profileUpdate",json!({"input":{
                "role":"Payments engineer","capabilities":["Ledger rollbacks"],"responsibilities":["Расчёты"]
            }}));
        }
        c.call("profileUpdate", json!({"input":{"role":"Ledger reviewer"}}));
        b.call("announce", json!({"status":"live"}));
        a.sync();
        let matches = a.call("who", json!({"query":"LEDGER payments расчёты"}));
        assert_eq!(matches.as_array().unwrap().len(), 2);
        assert_eq!(matches[0]["id"], B);
        assert_eq!(matches[0]["status"], "live");
        assert_eq!(matches[0]["sharedRooms"], json!([ROOM]));
        assert_eq!(
            matches[0]["matchedFields"],
            json!(["role", "capabilities", "responsibilities"])
        );
        assert_eq!(matches[1]["id"], "third");
        assert_eq!(a.call("who", json!({"query":"third"}))[0]["id"], "third");
        assert_eq!(a.call("who", json!({"query":"unlisted"})), json!([]));
        assert!(a.request("who", json!({"query":"  "})).is_err());
    });
}
