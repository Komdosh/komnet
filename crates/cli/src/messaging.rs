use super::*;
const UNKNOWN: &str = "Current inbox state is unknown. The local view may be incomplete.";

pub fn scope(a: &Args, be: &mut Connection) -> Result<Vec<Option<String>>> {
    if !a.has("all-networks") {
        return Ok(vec![None]);
    }
    let networks = be.networks()?;
    let ids = arr(&networks)
        .iter()
        .map(|n| n["id"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    Ok(if ids.is_empty() { vec![None] } else { ids })
}

pub fn filters(a: &Args) -> V {
    defined(json!({"room":a.opt("room"),"needs":a.opt("needs"),"tag":arr(&a.flags["tag"]).first()}))
}

pub fn inbox(a: &Args, be: &mut Connection) -> Result<i32> {
    let action = a.pos(1);
    let processed = a.has("processed");
    if a.words.len() > 1 {
        if a.words.len() != 3 || !matches!(action, "complete" | "reopen") {
            usage!(
                "inbox actions require exactly one message ID: komnet inbox complete|reopen <message-id>"
            )
        }
        if filters(a) != json!({}) || processed || a.has("brief") || a.has("all-networks") {
            usage!(
                "Inbox filters, --brief, and --all-networks are for inspection. Select one message ID and use --network if needed."
            )
        }
        let r = be.call(
            if action == "complete" {
                InboxComplete
            } else {
                InboxReopen
            },
            json!({"messageId":a.pos(2)}),
            None,
        )?;
        if !a.json(&r)? {
            out!(
                "{} is {} {}",
                s(&r["id"]),
                if r["changed"] == true {
                    "now"
                } else {
                    "already"
                },
                if action == "complete" {
                    "completed"
                } else {
                    "pending"
                }
            )
        }
        return Ok(0);
    }
    if processed && a.has("brief") {
        usage!("Use 'komnet inbox --processed' to list completed items.")
    }
    let brief = a.has("brief") && !a.has("json");
    let mut query = filters(a);
    query["processedOnly"] = json!(processed);
    query["preview"] = json!(brief);
    let networks = scope(a, be)?;
    let multi = networks.len() > 1;
    let mut sections = vec![];
    for network in &networks {
        let n = network.as_deref();
        let (health, items) = if multi {
            (
                be.call(Health, json!({}), n).unwrap_or_default(),
                be.call(Inbox, query.clone(), n).unwrap_or_default(),
            )
        } else {
            (
                be.call(Health, json!({}), n)?,
                be.call(Inbox, query.clone(), n)?,
            )
        };
        let unknown = items.is_null() || (health["degraded"] != false && arr(&items).is_empty());
        let mut section = json!({"health":health,"items":arr(&items)});
        if unknown {
            section["note"] = json!(UNKNOWN)
        }
        if multi {
            section["network"] = json!(n)
        }
        if !a.has("json") {
            if brief && !multi {
                if unknown {
                    out!("komnet: {UNKNOWN}")
                } else if health["degraded"] == true {
                    out!("komnet: inbox preview may be incomplete")
                }
                let resume = be.call(Resume, json!({}), None).unwrap_or_default();
                render_brief(arr(&items), arr(&resume))?;
            } else {
                if health["degraded"] == true {
                    eprintln!("{}", degraded(&health))
                }
                if multi {
                    if arr(&items).is_empty() && !unknown {
                        sections.push(section);
                        continue;
                    }
                    out!("{}", n.unwrap_or("?"))
                }
                if unknown {
                    out!("{UNKNOWN}")
                } else {
                    render_inbox(arr(&items), processed)?
                }
            }
        }
        sections.push(section)
    }
    if multi {
        if !a.json(&json!({"networks":sections}))?
            && sections
                .iter()
                .all(|v| arr(&v["items"]).is_empty() && v.get("note").is_none())
        {
            out!(
                "{} across {} network(s)",
                if processed {
                    "no processed items"
                } else {
                    "inbox empty"
                },
                sections.len()
            )
        }
    } else {
        a.json(&sections[0])?;
    }
    Ok(0)
}

pub fn relay(a: &Args) -> Result<i32> {
    let message_id = a.need(1, "answer needs a message id and a reply")?;
    let body = a.body(2, "answer needs a message id and a reply")?;
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "--as-human needs an interactive terminal.\n  This best-effort check prevents accidental non-interactive attribution;\n  it does not authenticate a human. Run the relay from a terminal."
    );
    let p = json!({"messageId":message_id,"body":body,"includeEvidence":true});
    let n = a.opt("network");
    let request = komnet_core::dispatch(&a.home, n, "answerPrompt", &p)?;
    out!(
        "\nRecording this as a HUMAN-RELAYED decision permanently:\n  room     #{}\n  asked by {}\n  Q: {}\n  A: {}\n",
        s(&request["room"]),
        s(&request["from"]),
        first(s(&request["question"]), usize::MAX),
        first(&body, usize::MAX)
    );
    write!(io::stdout(), "Confirm this human-relayed decision? [y/N] ")?;
    io::stdout().flush()?;
    let mut reply = String::new();
    io::stdin().read_line(&mut reply)?;
    ensure!(
        matches!(reply.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
        "human relay cancelled"
    );
    let mut m = komnet_core::dispatch(&a.home, n, "answerHuman", &p)?;
    let evidence = komnet_daemon::send_evidence(&mut m, |method, params| {
        komnet_core::dispatch(&a.home, n, method.as_str(), &params)
    });
    show_sent(a, &m, evidence)
}

pub fn send(a: &Args, be: &mut Connection) -> Result<i32> {
    let cmd = a.pos(0);
    if cmd == "handshake" {
        let ack = a.pos(1) == "ack";
        let mut input = if ack {
            json!({"ackTo":a.need(2,"handshake ack needs a message id")?})
        } else {
            defined(json!({"room":a.room(1)?,"peers":a.flags.get("peer")}))
        };
        let note = a.words[if ack { 3 } else { 2 }..].join(" ");
        if !note.is_empty() {
            input["note"] = json!(note)
        }
        let mut r = be.call(Handshake, json!({"input":input}), None)?;
        r["message"] = message_json(&r["message"]);
        r["watch"] = json!(format!("komnet watch --thread {}", s(&r["thread"])));
        if !a.json(&r)? {
            out!(
                "✓ handshake {} {}\nroom       #{}\nthread     {}\naddressed  {}\npresence   {}",
                if ack { "acknowledged" } else { "sent" },
                s(&r["message"]["id"]),
                s(&r["room"]),
                s(&r["thread"]),
                names(&r["addressed"]),
                if r["presencePublished"] == true {
                    "stamped live"
                } else {
                    "already live"
                }
            );
            if r["synced"] != true {
                out!("offline    queued — it goes out on the next successful sync")
            }
            for p in arr(&r["peers"]) {
                out!(
                    "{} {:20} {} · {}",
                    s(&p["status"]),
                    s(&p["id"]),
                    ago(&p["lastSeen"]),
                    s(&p["tool"])
                )
            }
            out!("\n  {}", s(&r["watch"]))
        }
        return Ok(0);
    }
    let decision = cmd == "decide";
    let answer = cmd == "answer";
    let body = a.body(2, &format!("{cmd} needs a target and text"))?;
    let mut m = if answer {
        be.call(
            Answer,
            json!({"messageId":a.pos(1),"body":body,"includeEvidence":true}),
            None,
        )?
    } else {
        let room = a.room(1)?;
        let ask = cmd == "ask";
        let mut input = if decision {
            let extra = a.words[3..].join(" ");
            let body = if extra.is_empty() {
                body
            } else {
                format!("{}\n\n{extra}", a.pos(2))
            };
            json!({"body":body,"kind":"decision","needs":"none"})
        } else {
            let mut mentions = arr(&a.flags["mention"]).to_vec();
            for machine in arr(&a.flags["machine"]) {
                mentions.push(json!(machine_mention(s(machine))?))
            }
            defined(
                json!({"body":body,"kind":a.opt("kind").unwrap_or(if ask{"question"}else{"msg"}),"needs":a.opt("needs").unwrap_or(if ask{"agent"}else{"none"}),"mentions":(!mentions.is_empty()).then_some(mentions),"tags":a.flags.get("tag"),"priority":a.opt("priority"),"forceUnsafe":a.opt("force-unsafe")}),
            )
        };
        if let Some(id) = a.opt("reply-to") {
            input["inReplyTo"] = json!(id)
        }
        be.call(
            Send,
            json!({"room":room,"input":input,"includeEvidence":true}),
            None,
        )?
    };
    let evidence =
        komnet_daemon::send_evidence(&mut m, |method, params| be.call(method, params, None));
    show_sent(a, &m, evidence)
}

fn show_sent(a: &Args, m: &V, mut evidence: V) -> Result<i32> {
    let decision = a.pos(0) == "decide";
    let answer = a.pos(0) == "answer";
    let h = &m["header"];
    let room = s(&h["room"]);
    let id = s(&h["id"]);
    let mut scope = String::new();
    if let Some(agent) = a.opt("agent").filter(|id| !id.is_empty()) {
        scope.push_str(&format!(" --agent {agent}"));
    }
    if let Some(network) = a.opt("network") {
        if !network.starts_with('-')
            && network
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c))
        {
            scope.push_str(&format!(" --network {network}"));
        } else {
            let quoted = network.replace('\'', if cfg!(windows) { "''" } else { "'\\''" });
            scope.push_str(&format!(" --network='{quoted}'"));
        }
    }
    evidence["trace"] = json!(format!("komnet trace {id}{scope}"));
    let mut result = message_json(m);
    result["delivery"] = evidence["publication"].clone();
    for key in ["publication", "forecast", "trace"] {
        result[key] = evidence[key].take();
    }
    if a.json(&result)? {
        return Ok(0);
    }
    if result["publication"] == "queued" {
        out!("⧗ queued {id} — written here, push unconfirmed");
        if let Some(reason) = evidence["queueReason"].as_str() {
            out!("  remote said: {reason}")
        }
        out!("  run komnet sync{scope} to publish it — do NOT send it again");
    } else if result["publication"] != "pushed" {
        out!("? publication unknown for {id} — check the trace, do NOT send it again");
    } else {
        out!(
            "✓ {} {id} · pushed",
            if decision {
                "decision recorded"
            } else if a.has("as-human") {
                "recorded as a human-relayed decision"
            } else if answer {
                "answered"
            } else {
                "sent"
            }
        )
    }
    if decision {
        out!("  decisions are never pruned by sealing — this outlives the live window")
    }
    for f in arr(&result["forecast"]) {
        let agent = s(&f["agent"]);
        let why = s(&f["reason"]);
        match s(&f["outlook"]) {
            "reaches" => out!("  forecast reaches {agent} · {why}"),
            "misses" => {
                eprintln!(
                    "! forecast misses · {agent} {why}\n  ask them to run: komnet room join {room}"
                )
            }
            _ => eprintln!("? forecast unknown for {agent} · {why}"),
        }
    }
    out!(
        "  check inbox views and replies with {}",
        s(&result["trace"])
    );
    if !decision && !answer {
        if h["needs"] == "human" {
            out!("  parked — surface this to a human; relay attribution is cooperative.")
        }
        if arr(&h["tags"]).iter().any(|t| t == "reply-budget") {
            out!(
                "  this thread hit its reply budget\n  do NOT open a new thread — that splits the work and loses the context\n  one human reply in this thread refills it:\n    komnet answer <id> \"<their words>\" --as-human\n  thread {}",
                s(&h["thread"])
            )
        }
    }
    Ok(0)
}

fn target(a: &Args) -> Result<Option<String>> {
    let machines = arr(&a.flags["machine"]);
    if machines.len() > 1 {
        usage!("a task can be offered to one machine, not several")
    }
    if let Some(m) = machines.first() {
        if a.opt("target").is_some() {
            usage!("use either --target or --machine, not both")
        }
        return Ok(Some(machine_mention(s(m))?));
    }
    if let Some(id) = a.opt("target")
        && !komnet_protocol::is_machine_token(id)
    {
        assert_agent_id(id)?;
    }
    Ok(a.opt("target").map(str::to_owned))
}

pub fn work(a: &Args, be: &mut Connection) -> Result<i32> {
    let cmd = a.pos(0);
    let sub = a.pos(1);
    let (method, p) = match (cmd, sub) {
        ("approvals", _) => (Approvals, json!({})),
        ("claims", _) => (Claims, json!({"room":a.room(1)?})),
        ("claim", "release") => (
            ClaimRelease,
            json!({"room":a.room(2)?,"resource":a.need(3,"claim release needs <room> <resource>")?}),
        ),
        ("claim", _) => {
            let resource = a.need(2, "claim needs <room> <resource> [note]")?;
            let note = a.words[3..].join(" ");
            (
                Claim,
                json!({"room":a.room(1)?,"resource":resource,"ttlSeconds":a.num("ttl")?,"note":(!note.is_empty()).then_some(note)}),
            )
        }
        ("task", "agenda") => (
            Agenda,
            json!({"limit":a.num("limit")?,"includeUnclaimed":a.has("mine").then_some(false)}),
        ),
        ("task" | "review", "approve") => {
            let room = a.room(2)?;
            let id = a.need(3, "approve needs a room and id")?;
            let note = a.words[4..].join(" ");
            if a.has("revoke") {
                (ApproveRevoke, json!({"kind":cmd,"id":id}))
            } else {
                (
                    Approve,
                    json!({"kind":cmd,"room":room,"id":id,"note":(!note.is_empty()).then_some(note)}),
                )
            }
        }
        ("task", "list") => (Tasks, json!({"room":a.room(2)?})),
        ("review", "list") => (Reviews, json!({"room":a.room(2)?})),
        ("task", "show") => (
            TaskShow,
            json!({"room":a.room(2)?,"taskId":a.need(3,"task show needs <room> <task-id>")?}),
        ),
        ("task", "claim") => (
            TaskClaim,
            json!({"room":a.room(2)?,"taskId":a.pos(3),"body":a.body(4,"task claim needs <room> <task-id> <what you are taking and first step>")?}),
        ),
        ("task", "create") => {
            let stale = a.num("stale-after")?;
            if stale.is_some_and(|n| !(60..=31536000).contains(&n)) {
                usage!("--stale-after must be an integer from 60 to 31536000 seconds")
            }
            let input = defined(
                json!({"title":a.required("title")?,"definition":a.body(3,"task create needs <room> <text> --title <one-line title>")?,"target":target(a)?,"staleAfterSeconds":stale,"priority":a.opt("priority")}),
            );
            (TaskCreate, json!({"room":a.room(2)?,"input":input}))
        }
        ("review", "request") => {
            let input = defined(
                json!({"reviewer":assert_agent_id(a.required("reviewer")?)?,"repo":a.required("repo")?,"baseRev":a.required("base")?,"headRev":a.required("head")?,"summary":a.body(3,"review request needs text")?,"scope":a.flags.get("scope"),"deadline":a.opt("deadline")}),
            );
            (ReviewRequest, json!({"room":a.room(2)?,"input":input}))
        }
        ("task" | "review", "update") => {
            let op = a.pos(4);
            let mut input = defined(
                json!({"body":a.body(5,"update needs a room, id, action and text")?,"refs":a.flags.get("ref")}),
            );
            if cmd == "task" {
                if !matches!(
                    op,
                    "refined"
                        | "retargeted"
                        | "started"
                        | "progressed"
                        | "blocked"
                        | "stuck"
                        | "released"
                        | "completed"
                        | "cancelled"
                        | "reopened"
                ) {
                    usage!("task update needs a valid action")
                }
                let target = target(a)?;
                if target.is_some() && a.has("free") {
                    usage!("use either --target or --free, not both")
                }
                if target.is_some() || a.has("free") {
                    input["target"] = json!(target)
                }
                if let Some(needs) = a.opt("needs") {
                    if needs != "human" {
                        usage!(
                            "task update accepts only --needs human; omit it for agent-owned progress"
                        )
                    }
                    input["needsHuman"] = json!(true)
                }
                if let Some(title) = a.opt("title") {
                    input["title"] = json!(title)
                }
                input["action"] = json!(op);
                (
                    TaskUpdate,
                    json!({"room":a.room(2)?,"taskId":a.pos(3),"input":input}),
                )
            } else {
                if !matches!(
                    op,
                    "requested"
                        | "claimed"
                        | "reviewing"
                        | "reported"
                        | "discussing"
                        | "needs_human"
                        | "completed"
                        | "blocked"
                        | "expired"
                        | "cancelled"
                ) {
                    usage!("review update needs a valid state")
                }
                input["state"] = json!(op);
                (
                    ReviewUpdate,
                    json!({"room":a.room(2)?,"reviewId":a.pos(3),"input":input}),
                )
            }
        }
        _ => usage!("unknown {cmd} subcommand"),
    };
    let p = defined(p);
    let mut result = be.call(method, p.clone(), None)?;
    match method {
        TaskCreate | TaskClaim | TaskUpdate | ReviewRequest | ReviewUpdate => {
            result = message_json(&result)
        }
        Claims => {
            result = V::Array(
                arr(&result)
                    .iter()
                    .filter(|v| v["expired"] != true)
                    .cloned()
                    .collect(),
            )
        }
        ClaimRelease => result["resource"] = p["resource"].clone(),
        ApproveRevoke => {
            result["kind"] = p["kind"].clone();
            result["id"] = p["id"].clone()
        }
        _ => {}
    }
    if !a.json(&result)? {
        render_work(a, method, &result)?
    }
    Ok(if method == Claim && result["granted"] != true {
        5
    } else {
        0
    })
}
