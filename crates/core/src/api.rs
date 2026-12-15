//! Public library operations that do not require a daemon. The Node adapter
//! supplies positional arguments and converts collections, dates and callbacks.
use super::*;
use std::process::Command;

mod documents;
mod network;

pub use state::State;
pub use transport::with_git_runner;

fn arg(v: &[V], i: usize) -> &V {
    v.get(i).unwrap_or(&V::Null)
}
fn clock(t: &V) -> i64 {
    t.as_i64().unwrap_or_else(|| Utc::now().timestamp_millis())
}

impl State {
    pub fn invoke(&self, method: &str, args: &[V]) -> Result<V> {
        let a = arg(args, 0);
        let b = arg(args, 1);
        let id = s(a);
        Ok(match method {
            "getHead" => json!(self.heads()?.get(id)),
            "setHead" => {
                self.head(id, s(b))?;
                V::Null
            }
            "allHeads" => json!(self.heads()?),
            "forgetRoom" => {
                self.forget(id)?;
                V::Null
            }
            "addToInbox" => {
                self.add(a, s(b))?;
                V::Null
            }
            "listInbox" => json!(self.inbox(a)?),
            "recordInboxViews" => {
                self.0.execute("INSERT OR IGNORE INTO meta(key,value) SELECT 'viewed:'||value,'' FROM json_each(?)",[a.to_string()])?;
                V::Null
            }
            "viewedInboxIds" => json!(self.viewed(id)?),
            "markProcessed" | "reopenInboxItem" | "resolveHumanItem" => json!(self.complete(
                id,
                method == "reopenInboxItem",
                method == "resolveHumanItem"
            )?),
            "pendingCount" => json!(self.pending(a.as_str())?),
            "hasPendingHumanDecision" => {
                json!(!self.inbox(&json!({"needs":"human","limit":1}))?.is_empty())
            }
            "lastActivityAt" => json!(
                self.0
                    .query_row("SELECT MAX(ts) FROM inbox", [], |row| row
                        .get::<_, Option<String>>(0))?
                    .as_deref()
                    .and_then(millis)
            ),
            "getMeta" => json!(self.get(id)?),
            "setMeta" => {
                self.set(id, s(b))?;
                V::Null
            }
            _ => bail!("unknown state method {method}"),
        })
    }
}
fn layout(root: &V, method: &str, a: &V, b: &V) -> Result<V> {
    let home = root.as_str().map_or_else(config::home, PathBuf::from);
    let registry = config::registry(&home);
    let id = s(a);
    let dir = || -> Result<PathBuf> {
        config::valid_network(id)?;
        Ok(home.join("networks").join(id))
    };
    Ok(json!(match method {
        "root" => home.clone(),
        "configPath" => home.join("config.yaml"),
        "policyPath" => home.join("policy.yaml"),
        "socketPath" => home.join("daemon.sock"),
        "logsDir" => home.join("logs"),
        "inboxDir" => home.join("inbox"),
        "networkDir" => dir()?,
        "gitDir" => dir()?.join("git"),
        "recordWorktree" => dir()?.join("net"),
        "roomWorktree" => dir()?.join("rooms").join(wire::assert_room_id(s(b))?),
        "statePath" => dir()?.join("state.db"),
        "outboxDir" => dir()?.join("outbox"),
        "approvalsPath" => dir()?.join("approvals.json"),
        "agentInboxDir" => home.join("inbox").join(wire::assert_agent_id(id)?),
        "agentRegistryRoot" => registry.to_owned(),
        "agentsDir" => registry.join("agents"),
        "machineIdentityPath" => registry.join("machine.json"),
        "agentHomeDir" => registry.join("agents").join(wire::assert_agent_id(id)?),
        _ => bail!("unknown layout path {method}"),
    }))
}
fn approval(method: &str, args: &[V]) -> Result<V> {
    let path = Path::new(s(arg(args, 0)));
    let a = arg(args, 1);
    let b = arg(args, 2);
    match method {
        "record" => policy::approve(path, "approve", a),
        "revoke" => Ok(
            policy::approve(path, "approveRevoke", &json!({"kind":a,"id":b}))?["revoked"].take(),
        ),
        "list" => Ok(json!(policy::grants(path)?)),
        "has" => Ok(json!(
            policy::grants(path)?
                .iter()
                .any(|g| g["id"] == *b && g["kind"] == *a)
        )),
        _ => bail!("invalid approval method {method}"),
    }
}
fn verify(mode: &str, input: &V) -> V {
    let cards = input
        .get("card")
        .map(std::slice::from_ref)
        .unwrap_or_default();
    let signers = input["allowedSignersPath"].as_str().map(Path::new);
    match messages::verify_input(
        mode,
        &input["message"],
        input["commitAuthorEmail"].as_str(),
        cards,
        signers,
    ) {
        Ok(()) => json!({"verified":true}),
        Err(e) => json!({"verified":false,"reason":e.to_string()}),
    }
}
fn collect(repo: &str, change: &V) -> Result<V> {
    let store = Path::new(repo);
    let room = wire::assert_room_id(s(&change["roomId"]))?;
    let to = s(&change["to"]);
    ensure!(
        to.bytes().all(|x| x.is_ascii_hexdigit()),
        "expected commit id"
    );
    let mut report = json!({"roomId":room,"from":change["from"],"to":to,"anomalies":[],"unreadable":[],"messages":[],"commitAuthors":{}});
    for rel in delivery::sync::paths(store, room, change["from"].as_str(), to, &mut report)? {
        match git(store, &["show", &format!("{to}:{rel}")])
            .and_then(|doc| wire::parse_message_at(&doc, &rel))
        {
            Ok(m) => {
                let id = s(&m["header"]["id"]);
                if let Ok(author) = git(
                    store,
                    &[
                        "log",
                        "-1",
                        "--format=%ae",
                        "--diff-filter=A",
                        to,
                        "--",
                        &rel,
                    ],
                ) {
                    report["commitAuthors"][id] = author.into();
                }
                report["messages"].as_array_mut().unwrap().push(m);
            }
            Err(e) => report["unreadable"]
                .as_array_mut()
                .unwrap()
                .push(json!({"path":rel,"error":e.to_string()})),
        }
    }
    Ok(report)
}
fn age(ms: f64) -> String {
    let mut value = (ms / 1000.).round();
    for (suffix, limit, divisor) in [("s", 120., 60.), ("m", 120., 60.), ("h", 48., 24.)] {
        if value < limit {
            return format!("{value}{suffix}");
        }
        value = (value / divisor).round();
    }
    format!("{value}d")
}
pub fn invoke(name: &str, args: &[V]) -> Result<V> {
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| arg(args, i));
    if let Some(method) = name.strip_prefix("layout.") {
        return layout(a, method, b, c);
    }
    if let Some(method) = name.strip_prefix("approval.") {
        return approval(method, args);
    }
    if let Some(method) = name.strip_prefix("network.") {
        return network::invoke(method, a, arr(b));
    }
    Ok(match name {
        "humanAge" => json!(age(a.as_f64().unwrap_or_default())),
        "shannonEntropy" => json!(policy::entropy(s(a))),
        "scanForSecrets" | "hasSecrets" => {
            let rules = arr(&b["extraRules"])
                .iter()
                .map(|x| Ok((s(&x["name"]), regex::Regex::new(s(&x["pattern"]))?)))
                .collect::<Result<Vec<_>>>()?;
            let findings = policy::scan_with(s(a), &rules, b["minEntropy"].as_f64().unwrap_or(3.2));
            if name == "hasSecrets" {
                json!(!findings.is_empty())
            } else {
                json!(findings)
            }
        }
        "describeFindings" => {
            let v = arr(a)
                .iter()
                .map(|f| {
                    format!(
                        "{} at line {}, column {}",
                        s(&f["rule"]),
                        f["line"],
                        f["column"]
                    )
                })
                .collect::<Vec<_>>();
            if v.is_empty() {
                json!("no findings")
            } else {
                json!(v.join("; "))
            }
        }
        "firstMeaningfulLine" => json!(first_meaningful_line(s(a))),
        "isApprovalMode" => json!(matches!(s(a), "always" | "remote" | "never")),
        "originOf" => json!(if a == b || strings(&c["localAgents"]).any(|x| a == x) {
            "local"
        } else {
            "remote"
        }),
        "approvalRequired" => {
            json!(b["inboundWork"] == "always" || b["inboundWork"] != "never" && a == "remote")
        }
        "parseLocalPolicy" => {
            let mut result = json!({});
            policy::apply(&mut result, &serde_yaml::from_str(s(a))?)
                .map_err(|e| anyhow!("{}: {e}", s(b)))?;
            result
        }
        "policyTemplate" => json!(include_str!("policy-template.txt")),
        "policySearchPath" => {
            let h = Path::new(s(a));
            let root = config::registry(h);
            let mut paths = vec![root.join("policy.yaml")];
            if h != root {
                paths.push(h.join("policy.yaml"));
            }
            json!(paths)
        }
        "loadLocalPolicy" => policy::local(Path::new(s(a)), false)?,
        "reduceClaims" => json!(work::reduce_claims(arr(a), clock(b))),
        "currentHolder" => json!(work::current_holder(arr(a), s(b))),
        "assessThreadPressure" => pressure(arr(a), s(b), None, c.as_u64().unwrap_or(1)),
        "assessReviewDiscussionPressure" => {
            pressure(arr(a), s(b), c.as_str(), d.as_u64().unwrap_or(1))
        }
        "reduceReviewTasks" => json!(work::reduce_review_tasks(arr(a))),
        "reduceTasks" => json!(work::reduce_tasks(arr(a), clock(b))),
        "reduceTaskDetail" => json!(work::reduce_task_detail(arr(a), s(b), clock(c))),
        "activeTaskThreads" => json!(work::active_threads(arr(a), "task")),
        "classifyAttention" => work::attention(arr(a), b),
        "buildAgenda" => work::build_agenda(arr(a), s(b), c, d.as_str()),
        "diffRoomHeads" => diff_room_heads(
            &serde_json::from_value(a.clone())?,
            &serde_json::from_value(b.clone())?,
            &serde_json::from_value(c.clone())?,
        ),
        "collectRoomUpdate" => collect(s(a), b)?,
        "shouldDeliverMessage" => json!(
            wire::is_addressed_to(
                &a["header"],
                s(b),
                strings(c).any(|x| a["header"]["room"] == x),
                d.as_str()
            ) || (a["header"]["from"] != *b
                && a["header"]["needs"] == "human"
                && arr(&a["header"]["mentions"]).is_empty())
        ),
        "clampWaitMs" => json!(delivery::wait_timeout(&json!({"timeoutMs":a}))),
        "signMessage" => {
            let mut cmd = Command::new("ssh-keygen");
            cmd.args(["-Y", "sign", "-f", s(b), "-n", "komnet"]);
            json!(
                messages::execute_ssh(&mut cmd, wire::canonical_form(a)?.as_bytes())
                    .ok()
                    .map(|v| v.trim().to_owned())
            )
        }
        "verifyMessage" => verify(s(a), b),
        "verifyGitAuthor" => verify("git", a),
        "verifySshSignature" => {
            let mut m = a.clone();
            m["header"]["sig"] = b.clone();
            verify("signed", &json!({"message":m,"allowedSignersPath":c}))
        }
        "renderDigest" | "renderDecision" => seal::render_api(name, args)?,
        _ => documents::invoke(name, args)?,
    })
}
