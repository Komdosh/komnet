use super::*;
fn options(v: &V) -> V {
    if v.is_object() { v.clone() } else { json!({}) }
}
pub(super) fn invoke(method: &str, context: &V, args: &[V]) -> Result<V> {
    let root = context["root"].as_str().context("missing network home")?;
    let home = Path::new(root);
    let config = &context["config"];
    let id = s(&config["id"]);
    config::valid_network(id)?;
    let identity = &context["identity"];
    wire::assert_agent_id(s(&identity["id"]))?;
    if method == "init" {
        let result = dispatch(
            home,
            Some(id),
            "init",
            &json!({"remote":config["remote"],"identity":identity}),
        )?;
        let cfg = crate::config(home)?;
        return Ok(
            json!({"createdNetwork":result["createdNetwork"],"config":cfg["networks"][id],"identity":cfg["agent"]}),
        );
    }
    let mut cfg = crate::config(home)?;
    ensure!(
        cfg["networks"][id].is_null() || cfg["agent"]["id"] == identity["id"],
        "network identity mismatch"
    );
    cfg["agent"] = identity.clone();
    cfg["networks"][id] = config.clone();
    let mut n = Network::new(home, id.to_owned(), cfg)?;
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| arg(args, i));
    if method == "open" {
        return Ok(V::Null);
    }
    let room = s(a);
    let mut p = json!({"room":room});
    let op = match method {
        "policy" => return policy::local(home, false),
        "publishAgentCard" => {
            let _l = n.lock()?;
            let mut q = a.clone();
            if q.is_object() {
                rename(&mut q, "presence", "status");
            }
            return Ok(json!(n.publish_card(&q)?));
        }
        "publishAgentProfile" => {
            let _l = n.lock()?;
            return Ok(json!(n.publish_profile(a, b)?));
        }
        "listAgents" => return Ok(json!(n.cards()?)),
        "listAgentDirectory" => "agents",
        "getAgentProfile" => return n.profile(a.as_str().unwrap_or(n.agent())),
        "listAgentProfiles" => {
            let mut result = vec![];
            for path in entries(&transport::checked_path(
                &n.record(),
                "rooms/komnet/profiles",
            )?)? {
                if path.extension().is_some_and(|s| s == "md")
                    && let Some(agent) = path.file_stem().and_then(|x| x.to_str())
                    && let Ok(doc) = n.profile(agent)
                {
                    result.push(doc)
                }
            }
            return Ok(json!(result));
        }
        "presenceRoster" => "presence",
        "resolveMentions" => return Ok(json!(agents::expand(a, &n.cards()?))),
        "listRooms" => "rooms",
        "createRoom" => {
            p = options(b);
            p["room"] = a.clone();
            "roomCreate"
        }
        "joinRoom" => "roomJoin",
        "leaveRoom" => "roomLeave",
        "readRoomConfig" => "roomShow",
        "send" => {
            if !arr(c).is_empty() && s(&b["forceUnsafe"]).trim().is_empty() {
                n.require(room, "send to")?;
                let body = b["body"].as_str().context("body is required")?;
                policy::check_findings(policy::scan_matches(body, arr(c), 3.2)?)?;
            }
            return n.send(room, b, b["authorKind"] == "human");
        }
        "forecastDelivery" => {
            p["agents"] = b.clone();
            "forecastDelivery"
        }
        "createTask" | "requestReview" => {
            p["input"] = b.clone();
            if method == "createTask" {
                "taskCreate"
            } else {
                "reviewRequest"
            }
        }
        "listReviewTasks" => "reviews",
        "listTasks" => "tasks",
        "updateReview" => {
            p["reviewId"] = b.clone();
            p["input"] = c.clone();
            "reviewUpdate"
        }
        "claimResource" => {
            p = options(c);
            p["room"] = a.clone();
            p["resource"] = b.clone();
            "claim"
        }
        "releaseResource" => {
            p["resource"] = b.clone();
            p["note"] = c.clone();
            return Ok(n.call("claimRelease", &p)?["released"].take());
        }
        "listClaims" if b["sync"] == false => {
            return Ok(json!(work::reduce_claims(&n.live(room)?, clock(&V::Null))));
        }
        "listClaims" => "claims",
        "showTask" => {
            p["taskId"] = b.clone();
            "taskShow"
        }
        "claimTask" => {
            p["taskId"] = b.clone();
            p["body"] = c.clone();
            "taskClaim"
        }
        "updateTask" => {
            p["taskId"] = b.clone();
            p["input"] = c.clone();
            "taskUpdate"
        }
        "agenda" => {
            p = options(a);
            "agenda"
        }
        "resume" => {
            p = json!({"limit":a});
            "resume"
        }
        "approveInboundWork" => {
            p = json!({"kind":a,"room":b,"id":c,"note":d});
            "approve"
        }
        "listApprovals" => "approvals",
        "revokeApproval" => {
            return Ok(n.call("approveRevoke", &json!({"kind":a,"id":b}))?["revoked"].take());
        }
        "answerPrompt" => {
            let item = n.item(s(a))?;
            return Ok(
                json!({"messageId":a,"room":item["room"],"from":item["from"],"question":item["body"],"answer":b}),
            );
        }
        "answer" => {
            p = json!({"messageId":a,"body":b});
            if c == true {
                "answerHuman"
            } else {
                if c == false && n.item(s(a))?["needs"] == "human" {
                    bail!("not recorded — the human did not confirm this answer")
                }
                "answer"
            }
        }
        "announce" => {
            p = options(b);
            p["status"] = a.clone();
            return Ok(n.call("announce", &p)?["published"].take());
        }
        "handshake" => {
            p = json!({"input":a});
            "handshake"
        }
        "publishReceipt" => return Ok(json!(n.receipt(room)?)),
        "readReceipts" => "receipts",
        "trace" => {
            p = json!({"messageId":a});
            "trace"
        }
        "discoverMentions" => {
            return n.limited_mentions(a["limitPerRoom"].as_u64().unwrap_or(25) as usize);
        }
        "waitForInbox" => {
            p = json!({"query":a});
            "waitInbox"
        }
        "read" | "history" | "decisions" => {
            p = options(b);
            p["room"] = a.clone();
            method
        }
        "search" => {
            p = options(b);
            p["query"] = a.clone();
            "search"
        }
        "gitIdentity" => {
            let ident = git(&n.record(), &["var", "GIT_AUTHOR_IDENT"]).unwrap_or_default();
            return Ok(ident
                .split_once('<')
                .and_then(|(name, tail)| {
                    tail.split_once('>')
                        .map(|(email, _)| json!({"name":name.trim(),"email":email}))
                })
                .unwrap_or_default());
        }
        "authenticityMode" => return Ok(json!(n.mode()?)),
        "readManifest" => {
            let path = transport::checked_path(&n.record(), ".komnet/net.yaml")?;
            return if path.try_exists()? {
                documents::manifest(&fs::read_to_string(path)?)
            } else {
                Ok(V::Null)
            };
        }
        "sealCandidates" => return Ok(json!(n.seal_candidates()?)),
        "sealDecision" => "sealCheck",
        "inspectTransport" => "doctor",
        "inbox" => return Ok(json!(n.inspect(a, false)?)),
        "inspectInbox" => {
            p = options(a);
            p["preview"] = b.clone();
            "inbox"
        }
        "updateInboxItem" => {
            p = json!({"messageId":a});
            match s(b) {
                "complete" => "inboxComplete",
                "reopen" => "inboxReopen",
                _ => bail!("invalid inbox action"),
            }
        }
        "drainOutbox" => {
            let _lock = n.lock()?;
            return Ok(json!(n.drain()?));
        }
        "health" => {
            let mut health = n.state.health()?;
            if let Some(at) = millis(s(&health["lastSyncAt"])) {
                health["ageSeconds"] = json!(((clock(a) - at + 500) / 1000).max(0))
            }
            return Ok(health);
        }
        "writeInboxFiles" => {
            n.stage()?;
            return Ok(json!(n.state.pending(None)?));
        }
        "status" | "surroundings" | "machines" | "peers" | "outbox" | "seal"
        | "roomsNeedingSeal" | "sync" | "machineRoom" => method,
        _ => bail!("unknown network method {method}"),
    };
    if matches!(op, "sealCheck" | "seal" | "roomsNeedingSeal")
        && let Some(overrides) = context.get("sealRetentions")
    {
        if op != "roomsNeedingSeal" {
            wire::assert_room_id(room)?;
        }
        return n.seal_with_retention(op, &p, overrides);
    }
    let result = n.call(op, &p)?;
    if matches!(op, "roomCreate" | "roomJoin" | "roomLeave" | "machineRoom") {
        return Ok(json!({"value":result,"subscriptions":n.subscriptions()}));
    }
    Ok(result)
}
