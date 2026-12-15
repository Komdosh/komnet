use super::*;

pub const AGENDA_RELATIONS: &[&str] = &["assigned", "offered", "created", "unclaimed"];
pub const INTERRUPT_REASONS: &[&str] = &["in-flight-thread", "needs-human", "blocking"];

fn relation(task: &V, agent: &str, machine: Option<&str>) -> Option<&'static str> {
    if wire::is_terminal_task_state(s(&task["state"])) {
        return None;
    }
    if task["assignee"] == agent {
        return Some("assigned");
    }
    let open = task["state"] == "open";
    let target = wire::task_target_machine(task["target"].as_str());
    if open && (task["target"] == agent || target.is_some() && target == machine) {
        return Some("offered");
    }
    if task["creator"] == agent {
        return Some("created");
    }
    (open && task["target"].is_null()).then_some("unclaimed")
}

fn rank(entry: &V) -> (bool, bool, usize, &str) {
    let relation = AGENDA_RELATIONS
        .iter()
        .position(|k| entry["relation"] == *k)
        .unwrap();
    (
        entry["needsAttention"] != true,
        entry["inFlight"] != true,
        relation,
        s(&entry["status"]["updatedAt"]),
    )
}

/// Counts and active threads cover the whole agenda. Only the ranked list is
/// truncated. When a busy agent omits includeUnclaimed, free work is still
/// counted, so the agent can distinguish a quiet room from a hidden backlog.
pub fn build_agenda(rooms: &[V], agent: &str, options: &V, machine: Option<&str>) -> V {
    let include = options["includeUnclaimed"].as_bool();
    let mut entries = Vec::new();
    let mut free = Vec::new();
    let mut active = Vec::new();
    let mut counts = json!({
        "assigned":0,"offered":0,"created":0,"unclaimed":0,"stale":0,"blocked":0,
        "stuck":0,"inFlight":0,"needsAttention":0
    });
    let mut count = |key: &str| counts[key] = json!(counts[key].as_u64().unwrap() + 1);
    for room in rooms {
        for status in arr(&room["tasks"]) {
            let Some(relation) = relation(&status["task"], agent, machine) else {
                continue;
            };
            let health = s(&status["health"]);
            let needs_attention = relation != "unclaimed" && health != "active";
            let in_flight = relation == "assigned" && health == "active";
            let entry = json!({"room":room["room"],"relation":relation,"inFlight":in_flight,"needsAttention":needs_attention,"status":status});
            if relation == "unclaimed" {
                if include != Some(false) {
                    count("unclaimed");
                    free.push(entry)
                }
                continue;
            }
            count(relation);
            if needs_attention {
                count("needsAttention")
            }
            if in_flight {
                count("inFlight");
                active.push(&status["thread"])
            }
            if matches!(health, "stale" | "blocked" | "stuck") {
                count(health)
            }
            entries.push(entry);
        }
    }
    if include.unwrap_or(active.is_empty()) {
        entries.extend(free)
    }
    entries.sort_by(|x, y| rank(x).cmp(&rank(y)));
    if let Some(n) = options["limit"].as_f64() {
        entries.truncate(n as usize)
    }
    json!({"entries":entries,"counts":counts,"inFlightThreads":active})
}

/// Never forward a full inbox row. The attention view intentionally exposes
/// only routing metadata and the highest-priority reason to interrupt.
pub fn attention(items: &[V], in_flight: &V) -> V {
    let threads: BTreeSet<_> = strings(in_flight).collect();
    let mut results = Vec::new();
    for row in items {
        let reason = if threads.contains(s(&row["thread"])) {
            "in-flight-thread"
        } else if row["needs"] == "human" {
            "needs-human"
        } else if row["priority"] == "blocking" {
            "blocking"
        } else {
            continue;
        };
        results.push(json!({
            "id":row["id"], "room":row["room"], "from":row["from"], "needs":row["needs"],
            "priority":row["priority"], "thread":row["thread"], "reason":reason
        }));
    }
    json!({"interrupting":results,"deferred":items.len()-results.len()})
}

impl Network {
    pub(crate) fn agenda(&self, p: &V) -> Result<V> {
        let now = Utc::now().timestamp_millis();
        let mut rooms = Vec::new();
        for room in self.subscriptions() {
            // An unreadable room must not hide work in other rooms.
            if let Ok(messages) = self.live(&room) {
                rooms.push(json!({"room":room,"tasks":reduce_tasks(&messages,now)}));
            }
        }
        Ok(build_agenda(&rooms, self.agent(), p, Some(self.machine())))
    }

    pub(super) fn resume(&self, p: &V) -> Result<V> {
        let list = self.agenda(&json!({"includeUnclaimed":false}))?;
        let limit = p["limit"].as_f64().unwrap_or(3.0) as usize;
        let mut points = Vec::new();
        for entry in arr(&list["entries"])
            .iter()
            .filter(|e| e["inFlight"] == true)
            .take(limit)
        {
            let room = s(&entry["room"]);
            let status = &entry["status"];
            let task = &status["task"];
            let mut point = json!({
                "room":room,"taskId":task["id"],"title":task["title"],"definition":status["definition"],
                "health":status["health"],"updatedAt":status["updatedAt"]
            });
            if let Ok(detail) = self.task_detail(room, s(&task["id"]))
                && let Some(last) = arr(&detail["events"]).last()
            {
                point["last"] = json!({"action":last["action"],"ts":last["ts"],"from":last["from"],"body":last["body"]});
            }
            points.push(point);
        }
        Ok(V::Array(points))
    }
}
