//! Derive ownership solely from immutable messages. Reviews follow a single
//! linear chain. Tasks can branch, but every branch must name an accepted
//! ancestor and satisfy the transition rules against the current snapshot.
use super::*;

pub(super) fn groups<'a>(messages: &'a [V], kind: &str, key: &str) -> Vec<Vec<&'a V>> {
    let mut groups = Vec::<Vec<&V>>::new();
    let mut indices = BTreeMap::new();
    for message in messages {
        if let Some(id) = message["header"][kind][key].as_str() {
            let index = *indices.entry(id).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[index].push(message);
        }
    }
    for events in &mut groups {
        events.sort_by(|a, b| wire::compare_messages(&a["header"], &b["header"]));
    }
    groups
}

pub(super) fn task_needs(state: &str) -> &'static str {
    if matches!(state, "open" | "blocked" | "stuck") {
        "agent"
    } else {
        "none"
    }
}

pub(super) fn review_needs(state: &str) -> &'static str {
    match state {
        "needs_human" => "human",
        "requested" | "reported" | "discussing" | "blocked" => "agent",
        _ => "none",
    }
}

fn root(h: &V, kind: &str) -> Result<()> {
    if kind == "review" {
        let r = &h["review"];
        wire::assert_initial_review_task(r, s(&h["from"]))?;
        ensure!(
            wire::is_thread_root(h),
            "the initial review event must be a thread root"
        );
        ensure!(
            h["kind"] == "question" && h["needs"] == "agent",
            "the initial review event must be a question with needs: agent"
        );
        ensure!(
            arr(&h["mentions"]).contains(&r["reviewer"]),
            "the initial review event must mention its declared reviewer"
        );
        return Ok(());
    }
    let task = &h["task"];
    ensure!(
        h["kind"] == "question",
        "the initial task event must have kind 'question'"
    );
    ensure!(
        wire::is_thread_root(h) && h["inReplyTo"].is_null(),
        "the initial task event must be the thread root"
    );
    ensure!(
        h["needs"] == "agent",
        "the initial task event must have needs 'agent'"
    );
    let target = task["target"].as_str().unwrap_or(wire::MENTION_ROOM);
    ensure!(
        strings(&h["mentions"]).any(|x| x == target),
        "the initial task event must mention {target}"
    );
    wire::assert_initial_task(task, s(&h["from"]))
}

fn advance(current: &V, h: &V, kind: &str, accepted: &BTreeSet<&str>) -> Result<()> {
    ensure!(
        h["thread"] == current["thread"],
        "{kind} events must stay in the task's root thread"
    );
    let state = s(&h[kind]["state"]);
    if kind == "review" {
        ensure!(
            h["inReplyTo"] == current["id"],
            "review events must form one linear reply chain"
        );
        ensure!(
            h["kind"] == "status",
            "review lifecycle transitions must be status messages"
        );
        let needs = review_needs(state);
        ensure!(
            h["needs"] == needs,
            "review state '{state}' must carry needs: {needs}"
        );
        return wire::assert_review_transition(&current["review"], &h["review"], s(&h["from"]));
    }
    ensure!(
        h["kind"] == "status",
        "task updates must have kind 'status'"
    );
    ensure!(
        h["inReplyTo"]
            .as_str()
            .is_some_and(|p| accepted.contains(p)),
        "task updates must reply to an accepted event in the task thread"
    );
    if h["needs"] == "human" {
        ensure!(
            matches!(state, "blocked" | "stuck"),
            "only a blocked or stuck task may request a human decision"
        );
    } else {
        let needs = task_needs(state);
        ensure!(
            h["needs"] == needs,
            "task state '{state}' must have needs '{needs}'"
        );
    }
    wire::assert_task_transition(&current["task"], &h["task"], s(&h["from"]))
}

fn event_view(message: &V) -> V {
    let h = &message["header"];
    json!({
        "messageId":h["id"], "ts":h["ts"], "from":h["from"], "authorKind":h["authorKind"],
        "action":h["task"]["action"], "state":h["task"]["state"], "needs":h["needs"],
        "body":message["body"], "refs":h["refs"]
    })
}

pub(super) fn iso_time(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn one(events: Vec<&V>, kind: &str, now: i64, detail: bool) -> Option<V> {
    let mut accepted: Vec<&V> = vec![];
    let mut ids = BTreeSet::new();
    let mut invalid = Vec::new();
    for message in events {
        let h = &message["header"];
        let check = match accepted.last() {
            Some(prev) => advance(&prev["header"], h, kind, &ids),
            None => root(h, kind),
        };
        match check {
            Ok(()) => {
                ids.insert(s(&h["id"]));
                accepted.push(message);
            }
            Err(error) => invalid.push(json!({"messageId":h["id"],"reason":error.to_string()})),
        }
    }
    let root = *accepted.first()?;
    let current = &accepted.last()?["header"];
    let mut status = json!({
        (kind):current[kind], "rootMessageId":root["header"]["id"],"currentMessageId":current["id"],
        "thread":root["header"]["thread"],"updatedAt":current["ts"],"invalidEvents":invalid
    });
    if kind == "review" {
        return Some(status);
    }
    let task = &current["task"];
    let definition = accepted
        .iter()
        .rev()
        .copied()
        .find(|m| m["header"]["task"]["action"] == "refined")
        .unwrap_or(root);
    let at = millis(s(&current["ts"]))?
        .checked_add(task["staleAfterSeconds"].as_i64()?.checked_mul(1000)?)?;
    let state = s(&task["state"]);
    let terminal = wire::is_terminal_task_state(state);
    let stale = !terminal && now >= at;
    let health = match state {
        "blocked" | "stuck" => state,
        _ if terminal => "done",
        _ if stale => "stale",
        _ => "active",
    };
    status["definitionMessageId"] = definition["header"]["id"].clone();
    status["definition"] = definition["body"].clone();
    status["staleAt"] = json!(iso_time(at)?);
    status["stale"] = json!(stale);
    status["health"] = json!(health);
    if detail {
        let mut participants = Vec::new();
        let mut views = Vec::new();
        for m in accepted {
            let author = s(&m["header"]["from"]);
            if !participants.contains(&author) {
                participants.push(author)
            }
            views.push(event_view(m));
        }
        status["events"] = V::Array(views);
        status["participants"] = json!(participants);
    }
    Some(status)
}

fn statuses(messages: &[V], kind: &str, now: i64) -> Vec<V> {
    let mut results: Vec<_> = groups(messages, kind, "id")
        .into_iter()
        .filter_map(|events| one(events, kind, now, false))
        .collect();
    results.sort_by(|a, b| s(&b["updatedAt"]).cmp(s(&a["updatedAt"])));
    results
}

pub fn reduce_tasks(messages: &[V], now: i64) -> Vec<V> {
    statuses(messages, "task", now)
}
pub fn reduce_review_tasks(messages: &[V]) -> Vec<V> {
    statuses(messages, "review", 0)
}
pub fn reduce_task_detail(messages: &[V], id: &str, now: i64) -> Option<V> {
    let mut events: Vec<_> = messages
        .iter()
        .filter(|m| m["header"]["task"]["id"] == id)
        .collect();
    events.sort_by(|a, b| wire::compare_messages(&a["header"], &b["header"]));
    one(events, "task", now, true)
}

pub fn active_threads(messages: &[V], kind: &str) -> BTreeSet<String> {
    statuses(messages, kind, 0)
        .into_iter()
        .filter(|row| {
            let state = s(&row[kind]["state"]);
            match kind {
                "task" => !wire::is_terminal_task_state(state),
                "review" => !wire::is_terminal_review_task_state(state),
                _ => false,
            }
        })
        .map(|row| s(&row["thread"]).to_owned())
        .collect()
}
