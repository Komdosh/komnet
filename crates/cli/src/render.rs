use super::*;
use chrono::{DateTime, Utc};
pub fn color(value: &str, code: &str) -> String {
    if io::stdout().is_terminal()
        && env::var_os("NO_COLOR").is_none()
        && env::var("TERM").as_deref() != Ok("dumb")
    {
        format!("\x1b[{code}m{value}\x1b[0m")
    } else {
        value.into()
    }
}
pub fn message_json(m: &V) -> V {
    let h = &m["header"];
    json!({"id":h["id"],"room":h["room"],"from":h["from"],"authorKind":h["authorKind"],"ts":h["ts"],"kind":h["kind"],"needs":h["needs"],"thread":h["thread"],"inReplyTo":h["inReplyTo"],"mentions":h["mentions"],"priority":h["priority"],"tags":h["tags"],"refs":h["refs"],"review":h["review"],"task":h["task"],"body":m["body"]})
}
pub fn first(body: &str, max: usize) -> String {
    let line = body.trim().lines().next().unwrap_or("");
    if line.chars().count() > max {
        format!(
            "{}…",
            line.chars().take(max.saturating_sub(1)).collect::<String>()
        )
    } else {
        line.into()
    }
}
pub fn ago(ts: &V) -> String {
    let Ok(then) = DateTime::parse_from_rfc3339(s(ts)) else {
        return "?".into();
    };
    let sec = ((Utc::now() - then.with_timezone(&Utc))
        .num_milliseconds()
        .max(0)
        + 500)
        / 1000;
    let min = (sec + 30) / 60;
    let hour = (min + 30) / 60;
    if sec < 45 {
        "just now".into()
    } else if min < 60 {
        format!("{min}m ago")
    } else if hour < 24 {
        format!("{hour}h ago")
    } else {
        format!("{}d ago", (hour + 12) / 24)
    }
}
fn count(v: &V) -> u64 {
    v.as_u64().unwrap_or_default()
}
fn list(v: &V, empty: &str) -> String {
    if arr(v).is_empty() {
        empty.to_string()
    } else {
        names(v)
    }
}
fn needs(v: &V) -> String {
    color(
        &format!("needs:{}", s(v)),
        match s(v) {
            "human" => "31",
            "agent" => "33",
            _ => "2",
        },
    )
}
pub fn render_project(sub: &str, v: &V) -> Result<()> {
    match sub {
        "bind" => {
            out!(
                "✓ project bound {}\n  network {}\n  role    {}",
                s(&v["path"]),
                s(&v["network"]),
                s(&v["role"])
            );
            if let Some(e) = v["publishError"].as_str() {
                out!(
                    "! binding saved, but the role could not be published yet\n  {e}\n  the next project MCP session retries it"
                )
            }
        }
        "unbind" => {
            if v["removed"] == true {
                out!("✓ project unbound {}", s(&v["path"]))
            } else {
                out!("no binding for {}", s(&v["path"]))
            }
        }
        "list" => {
            if arr(v).is_empty() {
                out!(
                    "no project bindings — add one from a project folder:\n  komnet project bind . --network <id> --role '<role>'"
                )
            }
            for r in arr(v) {
                out!(
                    "{} {}\n  {} · {}",
                    if r["current"] == true { "→" } else { " " },
                    s(&r["path"]),
                    s(&r["network"]),
                    s(&r["role"])
                )
            }
        }
        _ => {
            if !v["path"].is_null() {
                out!(
                    "→ {} · {}\n  bound by {}",
                    s(&v["network"]),
                    s(&v["role"]),
                    s(&v["path"])
                )
            } else {
                out!(
                    "no project binding; bare commands fall back to network {}\n  komnet project bind . --network <id> --role '<role>'",
                    s(&v["network"])
                )
            }
        }
    }
    Ok(())
}
pub fn render_policy(v: &V) -> Result<()> {
    let p = &v["policy"];
    let a = &p["approvals"];
    out!(
        "approvals\n  inboundWork  {}\n  localAgents  {}\n\nactivation",
        s(&a["inboundWork"]),
        list(&a["localAgents"], "none — every other agent is remote")
    );
    let a = &p["activation"];
    if a["mode"] == "off" {
        out!("  mode         off — komnet never starts an agent")
    } else {
        out!(
            "  mode         {}: {}\n  maxPerHour   {} (this spends your plan)",
            s(&a["mode"]),
            arr(&a["command"])
                .iter()
                .map(s)
                .collect::<Vec<_>>()
                .join(" "),
            a["maxPerHour"]
        )
    }
    if arr(&v["sources"]).is_empty() {
        out!(
            "\nall values are defaults; no policy file is present\nwrite a commented one:  komnet policy --init"
        )
    } else {
        out!("\nfrom: {}", names(&v["sources"]))
    }
    Ok(())
}
pub fn degraded(v: &V) -> String {
    let age = if v["ageSeconds"].is_null() {
        "never synced".into()
    } else {
        format!("last synced {}", ago(&v["lastSyncAt"]))
    };
    let since = if v["failingSince"].is_null() {
        String::new()
    } else {
        format!(" since {}", ago(&v["failingSince"]))
    };
    let why = v["reason"]
        .as_str()
        .map(|r| format!("\n  sync failing{since}: {r}"))
        .unwrap_or_default();
    format!(
        "! this view may be incomplete — {age}{why}\n  an empty local view leaves the current state unknown\n  check the transport: komnet doctor"
    )
}
pub fn render_inbox(items: &[V], processed: bool) -> Result<()> {
    if items.is_empty() {
        out!(
            "{}",
            if processed {
                "no processed inbox items match"
            } else {
                "inbox empty\n  komnet mentions — messages naming you in rooms you have not joined"
            }
        );
        return Ok(());
    }
    for i in items {
        let state = if i["processedAt"].is_null() {
            ago(&i["ts"])
        } else {
            format!("completed {}", ago(&i["processedAt"]))
        };
        out!(
            "{:16} {:18} {}  {}\n  {}  {state}",
            s(&i["room"]),
            s(&i["from"]),
            needs(&i["needs"]),
            first(s(&i["body"]), 68),
            s(&i["id"])
        )
    }
    let n = items.len();
    let human = items.iter().filter(|v| v["needs"] == "human").count();
    if processed {
        out!("\n{n} processed · restore one with 'komnet inbox reopen <message-id>'")
    } else if human > 0 {
        out!("\n{n} pending · {human} awaiting a human decision")
    } else {
        out!("\n{n} pending")
    }
    Ok(())
}
pub fn render_brief(items: &[V], resume: &[V]) -> Result<()> {
    if !resume.is_empty() {
        out!(
            "komnet: {} task(s) in flight — yours, already started",
            resume.len()
        );
        for r in resume {
            out!(
                "  [{}] {}  ({}, {})",
                s(&r["room"]),
                s(&r["title"]),
                s(&r["taskId"]),
                ago(&r["updatedAt"])
            );
            if let Some(last) = r.get("last") {
                out!(
                    "    last {}: {}",
                    s(&last["action"]),
                    first(s(&last["body"]), 160)
                )
            }
        }
        out!(
            "Continue this before starting anything new; 'komnet task show <room> <id>' has the full thread."
        )
    }
    if !items.is_empty() {
        if !resume.is_empty() {
            out!()
        }
        out!("komnet: {} pending message(s)", items.len());
        for i in items {
            out!(
                "  [{}] {} ({}): {}",
                s(&i["room"]),
                s(&i["from"]),
                s(&i["needs"]),
                first(s(&i["body"]), 100)
            )
        }
        out!(
            "Inspect with 'komnet inbox --json'. Reply or complete one item by its message ID when handled."
        )
    }
    Ok(())
}
fn status(a: &Args, v: &V) -> Result<()> {
    let selected = if env::var_os("KOMNET_HOME").is_some() {
        "KOMNET_HOME"
    } else if env::var_os("KOMNET_AGENT").is_some() {
        "KOMNET_AGENT"
    } else if a.opt("agent").is_some() {
        "--agent"
    } else {
        "default home"
    };
    let pending = if count(&v["pendingHuman"]) > 0 {
        format!(" ({} need a human)", v["pendingHuman"])
    } else {
        String::new()
    };
    out!(
        "{} {}\nagent      {} · {} ({selected})\nrooms      {}\npending    {}{pending}",
        s(&v["networkId"]),
        s(&v["remote"]),
        s(&v["agentId"]),
        a.home.display(),
        list(&v["subscriptions"], "none"),
        v["pending"]
    );
    out!("queued     {}", v["queued"]);
    let attention = &v["attention"];
    let interrupt = arr(&attention["interrupting"]);
    if !interrupt.is_empty() {
        let mut reasons = vec![];
        for i in interrupt {
            let r = s(&i["reason"]);
            if !reasons.contains(&r) {
                reasons.push(r)
            }
        }
        let wait = count(&attention["deferred"]);
        out!(
            "attention  {} worth stopping for ({}){}",
            interrupt.len(),
            reasons.join(", "),
            if wait > 0 {
                format!(" · {wait} can wait")
            } else {
                String::new()
            }
        )
    }
    if let Some(tasks) = v.get("tasks") {
        let owed = count(&tasks["assigned"]) + count(&tasks["offered"]);
        let mut line = format!("tasks      {owed} owed");
        for (k, name) in [
            ("unclaimed", "unclaimed"),
            ("needsAttention", "need attention"),
        ] {
            if count(&tasks[k]) > 0 {
                line.push_str(&format!(" · {} {name}", tasks[k]))
            }
        }
        if owed + count(&tasks["unclaimed"]) > 0 {
            line.push_str("  (komnet task agenda)")
        }
        out!("{line}")
    }
    let around = &v["surroundings"];
    let rooms = arr(&around["rooms"]);
    let threads = arr(&around["threads"]);
    let mut parts = vec![];
    if !rooms.is_empty() {
        parts.push(format!(
            "{} room(s) you have not joined: {}",
            rooms.len(),
            rooms.iter().take(4).map(s).collect::<Vec<_>>().join(", ")
        ))
    }
    if !threads.is_empty() {
        parts.push(format!(
            "{} conversation(s) started without you",
            threads.len()
        ))
    }
    if !parts.is_empty() {
        out!(
            "elsewhere  {}\n           komnet room list · komnet room join <id>",
            parts.join(" · ")
        )
    }
    let bad = v["health"]["degraded"] == true;
    out!(
        "last sync  {}{}",
        if v["lastSyncAt"].is_null() {
            "never".into()
        } else {
            ago(&v["lastSyncAt"])
        },
        if bad { "  · DEGRADED" } else { "" }
    );
    if bad {
        out!("{}", degraded(&v["health"]))
    }
    if v["mode"] == "daemon" {
        out!(
            "daemon     running · cadence {} · {} session(s)",
            v["daemon"]["cadence"].as_str().unwrap_or("?"),
            count(&v["daemon"]["sessions"])
        )
    } else {
        out!("daemon     not running — delivery is pull-based (komnet sync)")
    }
    Ok(())
}
fn trace(v: &V) -> Result<()> {
    out!(
        "{} #{} · from {} · needs:{}\n  ✓ stored    committed here — durable, cannot be lost",
        s(&v["id"]),
        s(&v["room"]),
        s(&v["from"]),
        s(&v["needs"])
    );
    if v["pushed"] == true {
        out!("  ✓ pushed    on the remote; every peer can fetch it")
    } else {
        out!("  ⧗ pushed    not on the remote yet — komnet sync")
    }
    if arr(&v["recipients"]).is_empty() {
        out!("  · addressed to nobody in particular — nothing to await")
    }
    for r in arr(&v["recipients"]) {
        let route = match s(&r["routable"]) {
            "yes" => "room subscribed",
            "no" => "room not subscribed",
            _ => "subscription unknown",
        };
        out!(
            "  {:20} {route} · {} · {}",
            s(&r["agent"]),
            if r["read"] == true {
                "exact inbox view recorded"
            } else {
                "no exact inbox view recorded"
            },
            if r["answered"] == true {
                "direct reply recorded"
            } else {
                "no direct reply found"
            }
        );
        if let Some(id) = r["roomReadThrough"].as_str() {
            out!("    room-level read progress through {id}")
        }
    }
    Ok(())
}
fn peer(r: &V) -> Result<()> {
    out!(
        "  {} {:20} {} · {}",
        s(&r["status"]),
        s(&r["id"]),
        r["role"].as_str().unwrap_or("role not published"),
        s(&r["tool"])
    );
    for key in ["focus", "workspace"] {
        if let Some(v) = r[key].as_str() {
            out!("    {key}: {v}")
        }
    }
    if count(&r["sessions"]) > 0 {
        out!("    {} session(s)", r["sessions"])
    }
    out!(
        "    rooms: {}",
        list(
            &r["rooms"],
            if r["rooms"].is_null() {
                "not published (older komnet)"
            } else {
                "none"
            }
        )
    );
    Ok(())
}
pub fn render(a: &Args, method: Method, v: &V) -> Result<()> {
    let rows = arr(v);
    let room = a.pos(1);
    match method {
        Status => status(a, v)?,
        Trace => trace(v)?,
        Rooms => {
            if rows.is_empty() {
                out!("no rooms yet — create one: komnet room create <name>")
            }
            for r in rows {
                out!(
                    "{} {:20} {}{}",
                    if r["subscribed"] == true {
                        "●"
                    } else {
                        "○"
                    },
                    s(&r["id"]),
                    s(&r["title"]),
                    if count(&r["pending"]) > 0 {
                        format!(" {} pending", r["pending"])
                    } else {
                        String::new()
                    }
                )
            }
        }
        RoomShow => {
            out!("{} ({})", s(&v["title"]), s(&v["id"]));
            if !s(&v["purpose"]).is_empty() {
                out!("{}", s(&v["purpose"]))
            }
            out!(
                "status {} · created {} by {}\nwindow {}d / {} msgs",
                s(&v["status"]),
                ago(&v["created"]),
                s(&v["createdBy"]),
                v["retention"]["windowDays"],
                v["retention"]["windowMessages"]
            )
        }
        Read | History => {
            if rows.is_empty() {
                out!("no messages")
            }
            for m in rows {
                let h = &m["header"];
                let mut marks = s(&h["kind"]).to_owned();
                if h["needs"] != "none" {
                    marks.push_str(&format!(" {}", needs(&h["needs"])))
                }
                if let Some(reply) = h["inReplyTo"].as_str() {
                    marks.push_str(&format!(
                        " ↳ {}",
                        reply.get(reply.len().saturating_sub(8)..).unwrap_or(reply)
                    ))
                }
                out!("{} {} · {marks}", s(&h["from"]), ago(&h["ts"]));
                for line in s(&m["body"]).trim_end().lines() {
                    out!("  {line}")
                }
                out!("  {}\n", s(&h["id"]))
            }
        }
        Search => {
            if rows.is_empty() {
                out!("no matches in the live window — try 'komnet history <room>' to search deeper")
            }
            for r in rows {
                let m = &r["message"];
                let h = &m["header"];
                let query = a.words[1..].join(" ").to_lowercase();
                let line = s(&m["body"])
                    .lines()
                    .find(|line| line.to_lowercase().contains(&query))
                    .unwrap_or_else(|| s(&m["body"]).lines().next().unwrap_or_default());
                out!(
                    "{} {} {}\n  {line}\n  {}",
                    s(&r["room"]),
                    s(&h["from"]),
                    ago(&h["ts"]),
                    s(&h["id"])
                )
            }
        }
        Decisions => {
            if rows.is_empty() {
                out!(
                    "no decisions recorded in {room} — 'komnet decide {room} \"<title>\"' records one"
                )
            }
            for d in rows {
                let seq = d["seq"]
                    .as_u64()
                    .map(|n| format!("#{n:04}"))
                    .unwrap_or_else(|| "live".into());
                out!(
                    "{seq} {} {}\n  {} · {} · {}",
                    s(&d["title"]),
                    if d["sealed"] == true {
                        "sealed"
                    } else {
                        "live"
                    },
                    s(&d["decidedBy"]),
                    ago(&d["decidedAt"]),
                    s(&d["sourceMessage"])
                );
                if let Some(id) = d["supersededBy"].as_str() {
                    out!("  superseded by {id}")
                }
            }
        }
        Networks => {
            if rows.is_empty() {
                out!("no networks configured\n  komnet init --repo <url>")
            }
            for r in rows {
                out!(
                    "{} {:18} {}\n  {}",
                    if r["current"] == true { "→" } else { " " },
                    s(&r["id"]),
                    list(&r["subscriptions"], "no rooms"),
                    s(&r["remote"])
                )
            }
            if rows.len() > 1 {
                out!(
                    "\nkomnet network use <id> · or --network <id> on any single command\nreads take --all-networks, so waiting does not mean picking one"
                )
            }
        }
        Sync => {
            out!(
                "polled {} room(s) · {} changed · {} new message(s) · {} delivered to inbox",
                v["roomsPolled"],
                arr(&v["changed"]).len(),
                v["recorded"],
                v["delivered"]
            );
            let anomalies = arr(&v["anomalies"]);
            if !anomalies.is_empty() {
                out!(
                    "⚠ {} protocol anomaly/anomalies (modified or deleted messages):",
                    anomalies.len()
                );
                for r in anomalies.iter().take(5) {
                    out!("  {} {}", s(&r["status"]), s(&r["path"]))
                }
            }
            if !arr(&v["unreadable"]).is_empty() {
                out!(
                    "⚠ {} unreadable message file(s)",
                    arr(&v["unreadable"]).len()
                )
            }
        }
        Receipts => {
            if rows.is_empty() {
                out!(
                    "no read receipts in #{room} yet\n  a full inbox view publishes exact read evidence for displayed items"
                )
            }
            for r in rows {
                let mark = match r["read"].as_bool() {
                    Some(true) => "✓",
                    Some(false) => "·",
                    None => " ",
                };
                let evidence = if r["readIds"].is_null() {
                    "legacy receipt".into()
                } else {
                    format!("{} exact views", arr(&r["readIds"]).len())
                };
                out!(
                    "{mark} {:20} {evidence} · room-level progress through {} · updated {}",
                    s(&r["agent"]),
                    r["readThrough"].as_str().unwrap_or("unknown"),
                    ago(&r["updatedAt"])
                )
            }
            if a.opt("reply-to").is_some() {
                out!("✓ means the receipt lists this exact message ID.")
            }
        }
        Mentions => {
            let mut rooms = vec![];
            if rows.is_empty() {
                out!("nothing addressed to you in rooms you do not follow")
            }
            for r in rows {
                let id = s(&r["room"]);
                if !rooms.contains(&id) {
                    rooms.push(id)
                }
                out!(
                    "{id:16} {:18} {}  {}\n  {}",
                    s(&r["from"]),
                    needs(&r["needs"]),
                    ago(&r["ts"]),
                    s(&r["id"])
                )
            }
            if !rooms.is_empty() {
                out!(
                    "\n{} mention(s) in {} room(s) you have not joined.",
                    rows.len(),
                    rooms.len()
                );
                for id in rooms {
                    out!("  komnet room join {id}")
                }
            }
        }
        SealCheck => {
            if v["shouldSeal"] == true {
                out!("due {} · keeping {}", s(&v["reason"]), v["keeping"])
            } else {
                out!("not due {}", s(&v["reason"]))
            }
        }
        Seal => {
            if v["sealed"] == 0 {
                out!(
                    "nothing sealed — {}",
                    v["skipped"]
                        .as_str()
                        .unwrap_or("nothing outside the window")
                )
            } else {
                out!(
                    "✓ sealed {} message(s) · keeping {}",
                    v["sealed"],
                    v["kept"]
                );
                for d in arr(&v["digests"]) {
                    out!("  digest    {}", s(d))
                }
                if arr(&v["digests"]).is_empty()
                    && let Some(d) = v["digest"].as_str()
                {
                    out!("  digest    {d}")
                }
                if count(&v["decisionsPromoted"]) > 0 {
                    out!(
                        "  decisions {} promoted (never pruned)",
                        v["decisionsPromoted"]
                    )
                }
                out!("  the sealed messages remain in git history: komnet history {room}")
            }
        }
        Agents => {
            if rows.is_empty() {
                out!("no agents registered")
            }
            for r in rows {
                out!(
                    "{:20} {} · {} · {} · {}\n  rooms: {}",
                    s(&r["id"]),
                    r["role"].as_str().unwrap_or("role not published"),
                    s(&r["human"]["name"]),
                    s(&r["human"]["timezone"]),
                    s(&r["tool"]),
                    list(&r["subscriptions"], "none")
                )
            }
        }
        ProfileGet | ProfileUpdate => {
            let v = if method == ProfileUpdate {
                out!(
                    "{}",
                    if v["published"] == true {
                        "✓ agent profile published"
                    } else {
                        "profile unchanged"
                    }
                );
                &v["profile"]
            } else {
                v
            };
            if v.is_null() {
                out!("no profile published");
                return Ok(());
            }
            let e = &v["environment"];
            out!(
                "{} — {}\nupdated {}\nmission       {}\ncurrent focus {}\nenvironment   {} · {}/{}{}",
                s(&v["id"]),
                s(&v["role"]),
                s(&v["updatedAt"]),
                s(&v["mission"]),
                s(&v["currentFocus"]),
                s(&e["client"]),
                s(&e["platform"]),
                s(&e["architecture"]),
                e["workspace"]
                    .as_str()
                    .map(|dir| format!(" · {dir}"))
                    .unwrap_or_default()
            );
            for (key, label) in [
                ("capabilities", "capabilities"),
                ("responsibilities", "responsibility"),
                ("constraints", "constraints"),
                ("canHelpWith", "can help with"),
            ] {
                out!("{label:14} {}", list(&v[key], "none declared"))
            }
        }
        Machines => {
            if rows.is_empty() {
                out!("no agents registered")
            }
            for r in rows {
                let label = if let Some(id) = r["id"].as_str() {
                    format!("machine:{id}")
                } else {
                    "(machine not published)".into()
                };
                out!(
                    "{label} · {} · {} agent(s), {} live{}",
                    names(&r["humans"]),
                    arr(&r["agents"]).len(),
                    r["live"],
                    if r["self"] == true {
                        "  ← this computer"
                    } else {
                        ""
                    }
                );
                if r["collision"] == true {
                    out!("  on the odd one out, run: komnet machine set <a-different-id>")
                }
                for x in arr(&r["agents"]) {
                    peer(x)?
                }
                out!()
            }
        }
        Peers => {
            let rows = if v.is_object() {
                out!("{} · {}", s(&v["id"]), s(&v["label"]));
                arr(&v["peers"])
            } else {
                rows
            };
            if rows.is_empty() {
                out!("  no other agent has registered on this computer")
            }
            for r in rows {
                peer(r)?
            }
        }
        MachineRoom => out!(
            "✓ #{}\n  the agents on this computer share it; anything sent here reaches them all",
            s(&v["room"])
        ),
        Announce => {
            if v["published"] == true {
                out!("✓ published presence: {}", s(&v["status"]))
            } else {
                out!("already {} — nothing to publish", s(&v["status"]))
            }
        }
        Presence => {
            if rows.is_empty() {
                out!("no agents registered")
            }
            for r in rows {
                out!(
                    "{}  {:20} {} · {} · {}",
                    s(&r["status"]),
                    s(&r["id"]),
                    ago(&r["lastSeen"]),
                    s(&r["human"]),
                    s(&r["timezone"])
                )
            }
        }
        _ => bail!("missing renderer for {}", method.as_str()),
    }
    Ok(())
}
fn owner(task: &V) -> &str {
    task["assignee"]
        .as_str()
        .or(task["target"].as_str())
        .unwrap_or("any agent")
}
fn state(row: &V) -> String {
    let state = s(&row["task"]["state"]);
    if row["stale"] == true {
        format!("stale/{state}")
    } else {
        state.into()
    }
}
fn detail(row: &V) -> Result<()> {
    let task = &row["task"];
    let events = arr(&row["events"]);
    let stale = if row["stale"] == true {
        format!("stale since {}", ago(&row["staleAt"]))
    } else {
        format!("stale after {}", s(&row["staleAt"]))
    };
    out!(
        "{}\n{} · {} · created by {} · updated {}\n{}  {stale}\n\ndefinition",
        s(&task["title"]),
        state(row),
        owner(task),
        s(&task["creator"]),
        ago(&row["updatedAt"]),
        s(&task["id"])
    );
    for line in s(&row["definition"]).trim_end().lines() {
        out!("  {line}")
    }
    out!(
        "\nhistory ({} events · {})",
        events.len(),
        names(&row["participants"])
    );
    for e in events {
        out!(
            "  {:11} {:18} {} · → {}{}",
            s(&e["action"]),
            s(&e["from"]),
            ago(&e["ts"]),
            s(&e["state"]),
            if e["needs"] == "human" {
                " needs:human"
            } else {
                ""
            }
        );
        for line in s(&e["body"]).trim_end().lines() {
            out!("    {line}")
        }
        for r in arr(&e["refs"]) {
            out!("    ref: {}", s(r))
        }
        out!("    {}", s(&e["messageId"]))
    }
    let invalid = arr(&row["invalidEvents"]);
    if !invalid.is_empty() {
        out!("\n{} rejected event(s)", invalid.len());
        for e in invalid {
            out!("  {}  {}", s(&e["messageId"]), s(&e["reason"]))
        }
    }
    Ok(())
}
fn agenda(v: &V) -> Result<()> {
    let entries = arr(&v["entries"]);
    if entries.is_empty() {
        out!("nothing on this agent's agenda");
        return Ok(());
    }
    for row in entries {
        let task = &row["status"]["task"];
        let mark = if row["needsAttention"] == true {
            "!"
        } else if row["inFlight"] == true {
            "▸"
        } else {
            " "
        };
        out!(
            "{mark} {:9} {:16} #{:15} {}\n    {}  {}",
            s(&row["relation"]),
            s(&row["status"]["health"]),
            s(&row["room"]),
            s(&task["title"]),
            s(&task["id"]),
            ago(&row["status"]["updatedAt"])
        )
    }
    let c = &v["counts"];
    let mut parts = vec![];
    for (key, label) in [
        ("inFlight", "in flight"),
        ("assigned", "assigned"),
        ("offered", "offered"),
        ("created", "created"),
        ("unclaimed", "unclaimed"),
        ("needsAttention", "need attention"),
    ] {
        let n = count(&c[key]);
        if n > 0 || !matches!(key, "inFlight" | "needsAttention") {
            parts.push(format!("{n} {label}"))
        }
    }
    out!("\n{}", parts.join(" · "));
    Ok(())
}
pub fn render_work(a: &Args, method: Method, v: &V) -> Result<()> {
    let rows = arr(v);
    let room = a.pos(2);
    let id = a.pos(3);
    let rev = |v: &V| s(&v["headRev"]).chars().take(12).collect::<String>();
    match method {
        TaskShow => detail(v)?,
        Agenda => agenda(v)?,
        Tasks | Reviews => {
            if rows.is_empty() {
                out!(
                    "no {}tasks in {room}",
                    if method == Reviews { "review " } else { "" }
                )
            }
            for r in rows {
                let conflicts = arr(&r["invalidEvents"]).len();
                let suffix = if conflicts == 0 {
                    String::new()
                } else {
                    format!(" · {conflicts} invalid event(s)")
                };
                if method == Tasks {
                    let t = &r["task"];
                    out!(
                        "{}  {:20} {} → {} · {}{suffix}",
                        s(&t["id"]),
                        state(r),
                        s(&t["title"]),
                        owner(t),
                        ago(&r["updatedAt"])
                    )
                } else {
                    let t = &r["review"];
                    out!(
                        "{}  {:11} {}@{} → {}{suffix}",
                        s(&t["id"]),
                        s(&t["state"]),
                        s(&t["repo"]),
                        rev(t),
                        s(&t["reviewer"])
                    )
                }
            }
        }
        TaskCreate => {
            let t = &v["task"];
            out!("✓ task created {}", s(&t["id"]));
            match t["target"].as_str() {
                None => out!("  open to any agent"),
                Some(target) => {
                    if let Some(machine) = target.strip_prefix("machine:") {
                        out!("  offered to every agent on {machine}")
                    } else {
                        out!("  target → {target}")
                    }
                }
            }
        }
        TaskClaim => out!("✓ task {id} claimed {}", s(&v["id"])),
        TaskUpdate | ReviewUpdate => {
            let kind = a.pos(0);
            out!("✓ {kind} {id} → {} {}", s(&v[kind]["state"]), s(&v["id"]));
            if v["needs"] == "human" {
                out!("  parked for a critical human decision; attribution remains cooperative.")
            }
        }
        ReviewRequest => {
            let r = &v["review"];
            out!(
                "✓ review requested {}\n  {}@{} → {}",
                s(&r["id"]),
                s(&r["repo"]),
                rev(r),
                s(&r["reviewer"])
            )
        }
        Approvals => {
            if rows.is_empty() {
                out!("nothing approved on this machine")
            }
            for r in rows {
                out!(
                    "{:7} {} #{} · {}",
                    s(&r["kind"]),
                    s(&r["id"]),
                    s(&r["room"]),
                    ago(&r["approvedAt"])
                );
                if let Some(note) = r["note"].as_str() {
                    out!("  {note}")
                }
            }
        }
        Approve => {
            let kind = a.pos(0);
            out!(
                "✓ approved locally {kind} {id}\n  recorded on this machine only — never published to the network\n  komnet {kind} {} {room} {id} …",
                if kind == "task" { "claim" } else { "update" }
            )
        }
        ApproveRevoke => {
            if v["revoked"] == true {
                out!("✓ approval withdrawn for {id}")
            } else {
                out!("{id} was not approved")
            }
        }
        Claims => {
            if rows.is_empty() {
                out!("nothing is claimed in {}", a.pos(1))
            }
            for r in rows {
                out!(
                    "{:28} {:18} since {} · expires {}",
                    s(&r["resource"]),
                    s(&r["holder"]),
                    ago(&r["since"]),
                    s(&r["expiresAt"])
                );
                if !s(&r["note"]).is_empty() {
                    out!("  {}", s(&r["note"]))
                }
                if !arr(&r["contenders"]).is_empty() {
                    out!("  waiting: {}", names(&r["contenders"]))
                }
            }
        }
        ClaimRelease => {
            if v["released"] == true {
                out!("✓ released {id}")
            } else {
                out!("you do not hold {id}")
            }
        }
        Claim => {
            let r = &v["status"];
            if v["granted"] == true {
                out!(
                    "✓ holding {room} until {}\n  release it when done: komnet claim release {} {room}",
                    r["expiresAt"].as_str().unwrap_or("?"),
                    a.pos(1)
                )
            } else {
                eprintln!(
                    "✗ {room} is held by {}",
                    r["holder"].as_str().unwrap_or("another agent")
                );
                if !r.is_null() {
                    eprintln!(
                        "  since {}, expires {}",
                        ago(&r["since"]),
                        s(&r["expiresAt"])
                    );
                    if !s(&r["note"]).is_empty() {
                        eprintln!("  \"{}\"", s(&r["note"]))
                    }
                }
            }
        }
        _ => bail!("missing renderer for {}", method.as_str()),
    }
    Ok(())
}
