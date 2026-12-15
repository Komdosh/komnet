use komnet_core::work::*;
use komnet_protocol as wire;
use serde_json::{Value as V, json};

const THEN: &str = "2026-08-12T10:00:00.000Z";
const TOPIC: &str = "tasks";
const ME: &str = "agent-b";
const OTHER: &str = "agent-a";

fn time() -> i64 {
    chrono::DateTime::parse_from_rfc3339(THEN)
        .unwrap()
        .timestamp_millis()
}
fn overlay(mut base: V, changes: V) -> V {
    base.as_object_mut()
        .unwrap()
        .extend(changes.as_object().unwrap().clone());
    base
}
fn fresh(creator: &str, target: Option<&str>) -> V {
    let task = wire::create_task(
        &json!({"id":wire::ulid(),"title":"Move records","creator":creator,"target":target}),
    )
    .unwrap();
    wire::create_message(&json!({
        "id":wire::ulid(),"room":TOPIC,"authorKind":"agent","from":creator,"task":task,"kind":"question","needs":"agent",
        "mentions":[target.unwrap_or("@room")],"body":"Original definition.\n","ts":THEN
    })).unwrap()
}

fn update(parent: &V, actor: &str, changes: V) -> V {
    let task = overlay(parent["header"]["task"].clone(), changes);
    let needs = if matches!(task["state"].as_str(), Some("open" | "blocked" | "stuck")) {
        "agent"
    } else {
        "none"
    };
    wire::create_message(&json!({
        "id":wire::ulid(),"room":TOPIC,"authorKind":"agent","from":actor,"task":task,"kind":"status","needs":needs,
        "inReplyTo":parent["header"]["id"],"thread":parent["header"]["thread"],"body":"event","ts":THEN
    })).unwrap()
}

fn chain(creator: &str, actor: &str) -> Vec<V> {
    let root = fresh(creator, None);
    let claimed = update(
        &root,
        actor,
        json!({"action":"claimed","state":"claimed","assignee":actor}),
    );
    let start = update(
        &claimed,
        actor,
        json!({"action":"started","state":"in_progress"}),
    );
    vec![root, claimed, start]
}

fn details(messages: &[V]) -> V {
    reduce_task_detail(
        messages,
        messages[0]["header"]["task"]["id"].as_str().unwrap(),
        time(),
    )
    .unwrap()
}

#[test]
fn k113_full_narrative() {
    let mut messages = chain(OTHER, ME);
    let mut progress = update(&messages[2], ME, json!({"action":"progressed"}));
    progress["body"] = json!("Reproduced on the first attempt.\n");
    progress["header"]["refs"] = json!(["acme/payments@abc123:src/refund.rs"]);
    messages.push(progress);
    let result = details(&messages);
    assert_eq!(result["task"]["state"], "in_progress");
    assert_eq!(result["task"]["assignee"], ME);
    assert_eq!(result["definition"], "Original definition.\n");
    assert_eq!(result["participants"], json!([OTHER, ME]));
    let events = result["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| e["action"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["created", "claimed", "started", "progressed"]
    );
    assert_eq!(events[3]["body"], messages[3]["body"]);
    assert_eq!(events[3]["refs"], messages[3]["header"]["refs"]);
}

#[test]
fn k114_refined_definition() {
    let mut messages = chain(OTHER, ME);
    let mut refined = update(
        &messages[2],
        "third",
        json!({"title":"Sharper title","action":"refined"}),
    );
    refined["body"] = json!("Sharper definition.\n");
    let bad = update(
        &refined,
        OTHER,
        json!({"action":"completed","state":"completed"}),
    );
    messages.extend([refined, bad]);
    let result = details(&messages);
    assert_eq!(result["definition"], "Sharper definition.\n");
    assert_eq!(result["definitionMessageId"], messages[3]["header"]["id"]);
    assert_eq!(result["task"]["title"], "Sharper title");
    assert_eq!(result["task"]["state"], "in_progress");
    assert_eq!(
        result["invalidEvents"][0]["messageId"],
        messages[4]["header"]["id"]
    );
    assert_eq!(result["events"].as_array().unwrap().len(), 4);
    assert_eq!(result["participants"], json!([OTHER, ME, "third"]));
}

#[test]
fn k115_absent_detail() {
    assert!(reduce_task_detail(&chain(OTHER, ME), &wire::ulid(), time()).is_none());
}
#[test]
fn k116_nonterminal_threads() {
    let mut messages = chain(OTHER, ME);
    assert_eq!(
        active_threads(&messages, "task")
            .into_iter()
            .collect::<Vec<_>>(),
        [messages[0]["header"]["thread"].as_str().unwrap()]
    );
    messages.push(update(
        &messages[2],
        ME,
        json!({"action":"completed","state":"completed"}),
    ));
    assert!(active_threads(&messages, "task").is_empty());
}

fn room(name: &str, messages: &[V]) -> V {
    json!({"room":name,"tasks":reduce_tasks(messages,time()+7200000)})
}
fn agenda(messages: &[V], opts: V) -> V {
    build_agenda(&[room(TOPIC, messages)], ME, &opts, None)
}
fn stalled() -> Vec<V> {
    let mut events = chain(OTHER, ME);
    for e in &mut events {
        e["header"]["task"]["staleAfterSeconds"] = json!(60);
    }
    events
}
#[test]
fn k117_relations_across_rooms() {
    let mut first = chain(OTHER, ME);
    first.push(fresh(OTHER, Some(ME)));
    let mut second = chain(ME, OTHER);
    second.push(fresh(OTHER, None));
    let rooms = [room("payments", &first), room("social", &second)];
    let result = build_agenda(&rooms, ME, &json!({"includeUnclaimed":true}), None);
    for (i, key) in AGENDA_RELATIONS.iter().enumerate() {
        assert_eq!(result["counts"][key], 1);
        assert_eq!(result["entries"][i]["relation"], *key);
        assert_eq!(
            result["entries"][i]["room"],
            if i < 2 { "payments" } else { "social" }
        );
    }
}
#[test]
fn k118_stalled_first() {
    let mut events = chain(OTHER, ME);
    events.extend(stalled());
    let a = agenda(&events, json!({}));
    assert_eq!(a["entries"][0]["status"]["health"], "stale");
    assert_eq!(a["entries"][0]["needsAttention"], true);
    assert_eq!(a["entries"][1]["needsAttention"], false);
    assert_eq!(a["counts"]["needsAttention"], 1);
    assert_eq!(a["counts"]["stale"], 1);
}
#[test]
fn k119_finished_and_free() {
    let mut events = chain(OTHER, ME);
    events.push(update(
        &events[2],
        ME,
        json!({"action":"completed","state":"completed"}),
    ));
    events.push(fresh(OTHER, None));
    let a = agenda(&events, json!({}));
    assert_eq!(a["counts"]["assigned"], 0);
    assert_eq!(a["counts"]["unclaimed"], 1);
    assert_eq!(
        agenda(&events, json!({"includeUnclaimed":false}))["entries"],
        json!([])
    );
}
#[test]
fn k120_owned_before_owed() {
    let mut events = chain(ME, OTHER);
    events.push(fresh(OTHER, Some(ME)));
    events.extend(chain(OTHER, ME));
    let a = agenda(&events, json!({}));
    assert_eq!(a["entries"][0]["relation"], "assigned");
    assert_eq!(a["entries"][0]["inFlight"], true);
    assert_eq!(a["entries"][2]["relation"], "created");
    assert_eq!(a["entries"][2]["inFlight"], false);
    assert_eq!(a["counts"]["inFlight"], 1);
    assert_eq!(a["inFlightThreads"], json!([events[4]["header"]["thread"]]));
}
#[test]
fn k121_free_offer_suppression() {
    let mut events = vec![fresh(OTHER, None)];
    let idle = agenda(&events, json!({}));
    assert_eq!(idle["entries"][0]["relation"], "unclaimed");
    assert_eq!(idle["counts"]["unclaimed"], 1);
    events.extend(chain(OTHER, ME));
    let busy = agenda(&events, json!({}));
    assert_eq!(busy["entries"].as_array().unwrap().len(), 1);
    assert_eq!(busy["entries"][0]["relation"], "assigned");
    assert_eq!(busy["counts"]["unclaimed"], 1);
    let explicit = agenda(&events, json!({"includeUnclaimed":true}));
    assert_eq!(explicit["entries"].as_array().unwrap().len(), 2);
    let mine = agenda(&events, json!({"includeUnclaimed":false}));
    assert_eq!(mine["entries"].as_array().unwrap().len(), 1);
    assert_eq!(mine["counts"]["unclaimed"], 0);
}
#[test]
fn k122_stalled_is_not_active() {
    let a = agenda(&stalled(), json!({}));
    assert_eq!(a["entries"][0]["inFlight"], false);
    assert_eq!(a["entries"][0]["needsAttention"], true);
    assert_eq!(a["counts"]["inFlight"], 0);
    assert_eq!(a["inFlightThreads"], json!([]));
}
#[test]
fn k123_limit_preserves_totals() {
    let mut events = chain(OTHER, ME);
    events.extend(chain(OTHER, ME));
    let a = agenda(&events, json!({"limit":1}));
    assert_eq!(a["entries"].as_array().unwrap().len(), 1);
    assert_eq!(a["counts"]["assigned"], 2);
    assert_eq!(a["inFlightThreads"].as_array().unwrap().len(), 2);
}

fn item(id: &str, fields: V) -> V {
    overlay(
        json!({"id":id,"room":TOPIC,"from":OTHER,"needs":"agent","priority":"normal","thread":"other"}),
        fields,
    )
}
#[test]
fn k127_filter_by_active_thread() {
    let a = attention(
        &[
            item("a", json!({"thread":"mine"})),
            item("b", json!({})),
            item("c", json!({})),
        ],
        &json!(["mine"]),
    );
    assert_eq!(a["deferred"], 2);
    assert_eq!(a["interrupting"].as_array().unwrap().len(), 1);
    assert_eq!(a["interrupting"][0]["id"], "a");
    assert_eq!(a["interrupting"][0]["reason"], "in-flight-thread");
}
#[test]
fn k128_interrupt_for_human_or_blocked() {
    let a = attention(
        &[
            item("a", json!({"needs":"human"})),
            item("b", json!({"priority":"blocking"})),
            item("c", json!({"needs":"none"})),
        ],
        &json!(["mine"]),
    );
    assert_eq!(a["interrupting"][0]["reason"], "needs-human");
    assert_eq!(a["interrupting"][1]["reason"], "blocking");
    assert_eq!(a["deferred"], 1);
}
#[test]
fn k129_thread_reason_first() {
    let a = attention(
        &[item(
            "a",
            json!({"thread":"mine","needs":"human","priority":"blocking"}),
        )],
        &json!(["mine"]),
    );
    assert_eq!(a["interrupting"][0]["reason"], "in-flight-thread");
}
#[test]
fn k130_no_message_contents() {
    let a = attention(
        &[item(
            "a",
            json!({"thread":"mine","body":"private","path":"local"}),
        )],
        &json!(["mine"]),
    );
    assert_eq!(
        a["interrupting"],
        json!([item(
            "a",
            json!({"thread":"mine","reason":"in-flight-thread"})
        )])
    );
}
#[test]
fn k131_idle_human() {
    let a = attention(
        &[
            item("a", json!({"thread":"mine"})),
            item("b", json!({"needs":"human"})),
        ],
        &json!([]),
    );
    assert_eq!(a["interrupting"][0]["id"], "b");
    assert_eq!(a["interrupting"][0]["reason"], "needs-human");
    assert_eq!(a["deferred"], 1);
}

const RESOURCE: &str = "core/social/graph";
fn lease(holder: &str, action: &str, ttl: u64, minute: u32) -> V {
    let claim=wire::create_claim(&json!({"id":wire::ulid(),"resource":RESOURCE,"holder":holder,"ttlSeconds":ttl,"action":action})).unwrap();
    wire::create_message(&json!({
        "id":wire::ulid(),"room":TOPIC,"authorKind":"agent","from":holder,"kind":"status","needs":"none",
        "body":"working\n","claim":claim,"ts":format!("2026-08-12T10:{minute:02}:00.000Z")
    })).unwrap()
}

#[test]
fn k143_first_holder_wins() {
    let a = lease(OTHER, "held", 600, 0);
    let b = lease(ME, "held", 600, 1);
    let states = reduce_claims(&[b, a], time() + 300000);
    assert_eq!(states[0]["holder"], OTHER);
    assert_eq!(states[0]["contenders"], json!([ME]));
    assert_eq!(states[0]["expired"], false);
}
#[test]
fn k144_ttl_expiry() {
    let held = lease(OTHER, "held", 60, 0);
    let exp = reduce_claims(std::slice::from_ref(&held), time() + 60000);
    assert_eq!(exp[0]["expired"], true);
    assert!(current_holder(&exp, RESOURCE).is_none());
    let states = reduce_claims(&[held, lease(ME, "held", 600, 4)], time() + 300000);
    assert_eq!(current_holder(&states, RESOURCE).unwrap()["holder"], ME);
}
#[test]
fn k145_renew_and_release() {
    let mut events = vec![lease(OTHER, "held", 120, 0), lease(OTHER, "held", 600, 1)];
    let now = time() + 300000;
    assert_eq!(
        current_holder(&reduce_claims(&events, now), RESOURCE).unwrap()["holder"],
        OTHER
    );
    events.push(lease(ME, "released", 600, 2));
    assert_eq!(
        current_holder(&reduce_claims(&events, now), RESOURCE).unwrap()["holder"],
        OTHER
    );
    events.push(lease(OTHER, "released", 600, 3));
    assert!(current_holder(&reduce_claims(&events, now), RESOURCE).is_none());
}

#[test]
fn k220_machine_claim() {
    let root = fresh(OTHER, Some("machine:desk"));
    let claimed = update(
        &root,
        ME,
        json!({"state":"claimed","action":"claimed","assignee":ME,"assigneeMachine":"desk"}),
    );
    let result = reduce_tasks(&[claimed, root], time());
    assert_eq!(result[0]["task"]["assignee"], ME);
    assert_eq!(result[0]["invalidEvents"], json!([]));
}
#[test]
fn k221_wrong_machine() {
    let root = fresh(OTHER, Some("machine:desk"));
    let next = overlay(
        root["header"]["task"].clone(),
        json!({"state":"claimed","action":"claimed","assignee":ME,"assigneeMachine":"other"}),
    );
    let err = wire::create_message(&json!({"task":next})).unwrap_err();
    assert!(
        err.to_string()
            .contains("task_assignee_machine must be the machine named by task_target")
    );
}
#[test]
fn k222_agent_target_cannot_be_taken() {
    let root = fresh(OTHER, Some("different"));
    let before = &root["header"]["task"];
    let mut next = overlay(
        before.clone(),
        json!({"state":"claimed","action":"claimed","assignee":ME}),
    );
    let err = wire::assert_task_transition(before, &next, ME).unwrap_err();
    assert!(err.to_string().contains("targeted to another agent"));
    next["assignee"] = json!("different");
    wire::assert_task_transition(before, &next, "different").unwrap();
}
#[test]
fn k223_target_needs_machine() {
    let root = fresh(OTHER, Some("machine:desk"));
    let next = overlay(
        root["header"]["task"].clone(),
        json!({"state":"claimed","action":"claimed","assignee":ME}),
    );
    let err = wire::create_message(&json!({"task":next})).unwrap_err();
    assert!(
        err.to_string()
            .contains("must record task_assignee_machine")
    );
}

#[test]
fn k297_review_branch_reduction() {
    let review =
        wire::create_review_task(&json!({"id":wire::ulid(),"requester":OTHER,"reviewer":ME,
        "repo":"github.com/acme/payments","baseRev":"1".repeat(40),"headRev":"2".repeat(40)}))
        .unwrap();
    let event = |author: &str, state: &str, reply: Option<&V>| {
        wire::create_message(&json!({
            "id":wire::ulid(),"room":TOPIC,"from":author,"authorKind":"agent",
            "kind":if state=="requested"{"question"}else{"status"},"needs":if state=="completed"{"none"}else{"agent"},
            "mentions":[ME],"body":state,"review":overlay(review.clone(),json!({"state":state})),
            "thread":reply.map(|v|&v["header"]["thread"]),"inReplyTo":reply.map(|v|&v["header"]["id"])
        })).unwrap()
    };
    let malformed = event(ME, "discussing", None);
    let root = event(OTHER, "requested", None);
    let report = event(ME, "reported", Some(&root));
    let losing = event(ME, "blocked", Some(&root));
    let done = event(OTHER, "completed", Some(&report));
    let result = reduce_review_tasks(&[
        done.clone(),
        losing.clone(),
        root,
        malformed.clone(),
        report,
    ]);
    assert_eq!(result[0]["review"]["state"], "completed");
    assert_eq!(result[0]["currentMessageId"], done["header"]["id"]);
    let invalid = result[0]["invalidEvents"].as_array().unwrap();
    assert_eq!(invalid.len(), 2);
    assert_eq!(invalid[0]["messageId"], malformed["header"]["id"]);
    assert_eq!(invalid[1]["messageId"], losing["header"]["id"]);
}
#[test]
fn k341_refinement_claim_race_staleness() {
    let mut root = fresh(OTHER, None);
    root["header"]["task"]["staleAfterSeconds"] = json!(60);
    let first = update(&root, "third", json!({"action":"refined","title":"First"}));
    let mut second = update(&root, ME, json!({"action":"refined","title":"Final"}));
    second["body"] = json!("Final refined definition.\n");
    let winner = update(
        &second,
        OTHER,
        json!({"action":"claimed","state":"claimed","assignee":OTHER}),
    );
    let loser = update(
        &second,
        ME,
        json!({"action":"claimed","state":"claimed","assignee":ME}),
    );
    let result = reduce_tasks(
        &[loser.clone(), second, root, winner, first],
        time() + 120000,
    );
    assert_eq!(result[0]["task"]["title"], "Final");
    assert_eq!(result[0]["task"]["assignee"], OTHER);
    assert_eq!(result[0]["definition"], "Final refined definition.\n");
    assert_eq!(result[0]["stale"], true);
    assert_eq!(result[0]["health"], "stale");
    assert_eq!(result[0]["invalidEvents"].as_array().unwrap().len(), 1);
    assert_eq!(
        result[0]["invalidEvents"][0]["messageId"],
        loser["header"]["id"]
    );
}
#[test]
fn k343_human_on_claim() {
    let mut events = chain(OTHER, ME);
    events.truncate(2);
    events[1]["header"]["needs"] = json!("human");
    let result = reduce_tasks(&events, time());
    assert_eq!(result[0]["task"]["state"], "open");
    assert_eq!(
        result[0]["invalidEvents"][0]["messageId"],
        events[1]["header"]["id"]
    );
}
