use super::*;

pub fn run(a: &Args, be: &mut Connection) -> Result<i32> {
    let (method, params) = match a.pos(0) {
        "waiting" if a.words.len() == 1 => (Waiting, defined(json!({"limit": a.num("limit")?}))),
        "stats" if a.words.len() == 1 => (Stats, json!({"since": a.opt("since").unwrap_or("7d")})),
        "who" => (Who, json!({"query": a.body(1, "who needs a query")?})),
        _ => usage!("unexpected arguments to {}", a.pos(0)),
    };
    let result = be.call(method, params, None)?;
    if a.json(&result)? {
        return Ok(0);
    }
    let health = &result["health"];
    if health["degraded"] == true {
        eprintln!("{}", degraded(health));
    }
    match method {
        Waiting => {
            let entries = arr(&result["entries"]);
            out!(
                "{} of {} unanswered questions · oldest first",
                entries.len(),
                result["total"]
            );
            for q in entries {
                let state = if q["queued"] == true {
                    "queued · run komnet sync"
                } else if q["pushed"] == true {
                    "pushed"
                } else {
                    "publication unknown"
                };
                out!(
                    "#{} · {} · needs:{} · {}",
                    s(&q["room"]),
                    ago(&q["ts"]),
                    s(&q["needs"]),
                    state
                );
                out!("  {}  {}", s(&q["id"]), s(&q["preview"]));
                if arr(&q["recipients"]).is_empty() {
                    out!("  no known recipients");
                }
                for peer in arr(&q["recipients"]) {
                    let route = match s(&peer["routable"]) {
                        "yes" => "subscribed",
                        "no" => "not subscribed",
                        _ => "subscription unknown",
                    };
                    let view = if peer["read"] == true {
                        "viewed"
                    } else {
                        "no recorded view"
                    };
                    out!("  {} · {route} · {view}", s(&peer["agent"]));
                }
            }
        }
        Who => {
            if arr(&result).is_empty() {
                out!("No matching peers. Try fewer keywords or inspect komnet agents.");
            }
            for peer in arr(&result) {
                let rooms = names(&peer["sharedRooms"]);
                out!(
                    "{} · {} · {}",
                    s(&peer["id"]),
                    s(&peer["status"]),
                    peer["role"].as_str().unwrap_or("no role listed")
                );
                out!(
                    "  matches {} · shared rooms {}",
                    names(&peer["matchedFields"]),
                    if rooms.is_empty() { "none" } else { &rooms }
                );
            }
        }
        Stats => {
            let median = match result["medianResponseMs"].as_f64() {
                Some(ms) if ms < 1000. => format!("{ms} ms"),
                Some(ms) if ms < 60000. => format!("{:.1} s", ms / 1000.),
                Some(ms) if ms < 3600000. => format!("{:.1} min", ms / 60000.),
                Some(ms) => format!("{:.1} h", ms / 3600000.),
                None => "no answers".into(),
            };
            out!(
                "Subscribed rooms · live messages · last {}",
                s(&result["since"])
            );
            out!(
                "Questions   {} answered · {} unanswered · median first answer {median}",
                result["answered"],
                result["unanswered"]
            );
            out!(
                "Routing     {} messages with estimated subscription misses",
                result["estimatedSubscriptionMisses"]
            );
            out!(
                "Tasks       {} completed · {} currently stalled (all ages)",
                result["tasksCompleted"],
                result["tasksStalled"]
            );
            out!("Decisions   {}", result["decisions"]);
        }
        _ => unreachable!(),
    }
    Ok(0)
}
