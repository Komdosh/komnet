use anyhow::{Result, bail, ensure};
use komnet_daemon::{Backend, INBOX_DRAIN_DISABLED, Method::*};
use serde_json::{Value, json};
use std::sync::LazyLock;

pub static TOOLS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("tools.json")).expect("checked tool schema")
});
pub fn schema(name: &str) -> Option<&'static Value> {
    TOOLS["tools"]
        .as_array()?
        .iter()
        .find(|t| t["name"] == name)
        .map(|t| &t["inputSchema"])
}

/// The schema and the validator share constraints. Extra arguments are stripped
/// before dispatch, just as on the original SDK surface.
fn validate(v: &Value, r: &Value) -> Result<()> {
    if let Some(alternatives) = r["anyOf"].as_array() {
        ensure!(
            alternatives.iter().any(|a| validate(v, a).is_ok()),
            "Invalid input"
        );
        return Ok(());
    }
    let kind = r["type"].as_str().unwrap_or_default();
    let matches = match kind {
        "null" => v.is_null(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "integer" => v.as_f64().is_some_and(|n| n.fract() == 0.),
        "boolean" => v.is_boolean(),
        _ => false,
    };
    ensure!(matches, "Invalid input: expected {kind}");
    if let Some(values) = r["enum"].as_array() {
        ensure!(
            values.contains(v),
            "Invalid option: expected one of {}",
            r["enum"]
        )
    }
    if let Some(c) = r.get("const") {
        ensure!(v == c, "Invalid input: expected {c}")
    }
    if let Some(s) = v.as_str() {
        let n = s.encode_utf16().count() as u64;
        ensure!(
            n >= r["minLength"].as_u64().unwrap_or(0)
                && n <= r["maxLength"].as_u64().unwrap_or(u64::MAX),
            "Invalid string length"
        );
        if r.get("pattern").is_some() {
            ensure!(
                matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit()),
                "expected a full git object id"
            )
        }
    }
    if let Some(n) = v.as_f64() {
        ensure!(
            r["exclusiveMinimum"].as_f64().is_none_or(|min| n > min)
                && r["minimum"].as_f64().is_none_or(|min| n >= min)
                && r["maximum"].as_f64().is_none_or(|max| n <= max),
            "Number out of range"
        )
    }
    if let Some(a) = v.as_array() {
        ensure!(
            a.len() as u64 <= r["maxItems"].as_u64().unwrap_or(u64::MAX),
            "Too many items"
        );
        for value in a {
            validate(value, &r["items"])?
        }
    }
    Ok(())
}

pub fn arguments(name: &str, raw: &Value) -> Result<Value> {
    let spec = schema(name).ok_or_else(|| anyhow::anyhow!("Tool {name} not found"))?;
    ensure!(
        raw.is_object(),
        "Input validation error: Invalid arguments for tool {name}: expected object"
    );
    let mut args = json!({});
    let mut errors = vec![];
    for (key, rule) in spec["properties"].as_object().into_iter().flatten() {
        if let Some(v) = raw.get(key).or_else(|| rule.get("default")) {
            if let Err(e) = validate(v, rule) {
                errors.push(format!("{key}: {e}"))
            } else if name == "komnet_inbox_item"
                && key == "messageId"
                && !komnet_protocol::is_ulid(v.as_str().unwrap_or_default())
            {
                errors.push("messageId: Expected a message ULID".to_string());
            } else if rule["type"] == "integer" {
                args[key] = json!(v.as_f64().unwrap_or_default() as i64)
            } else {
                args[key] = v.clone()
            }
        } else if spec["required"]
            .as_array()
            .is_some_and(|a| a.iter().any(|k| k == key))
        {
            let kind = rule["type"].as_str().unwrap_or("value");
            errors.push(format!(
                "{key}: Invalid input: expected {kind}, received undefined"
            ));
        }
    }
    ensure!(
        errors.is_empty(),
        "Input validation error: Invalid arguments for tool {name}: {}",
        errors.join(", ")
    );
    Ok(args)
}

fn pick(a: &Value, keys: &[&str]) -> Value {
    let mut value = json!({});
    for key in keys {
        if let Some(v) = a.get(*key) {
            value[*key] = v.clone()
        }
    }
    value
}
pub fn inbox(b: &mut dyn Backend, p: Value, n: Option<&str>) -> Result<Value> {
    let health = b.call(Health, json!({}), n)?;
    let items = b.call(Inbox, p, n)?;
    let mut result = json!({"health":health,"items":items});
    if health["degraded"] == true && items.as_array().is_some_and(Vec::is_empty) {
        result["note"] = json!("Current inbox state is unknown. The local view may be incomplete.");
    }
    Ok(result)
}
pub fn run(b: &mut dyn Backend, name: &str, a: &Value, project: Option<&Value>) -> Result<Value> {
    let room = &a["room"];
    let network = a["network"].as_str();
    let action = a["action"].as_str().unwrap_or("");
    let scope = a["scope"].as_str().unwrap_or("");
    let need = |keys: &[&str]| -> Result<()> {
        for key in keys {
            ensure!(
                a.get(*key).is_some(),
                "{name}: action={action} requires `{key}`"
            )
        }
        Ok(())
    };
    let fields = |keys: &[&str]| pick(a, keys);
    match name {
        "komnet_inbox" => {
            ensure!(a["drain"] != true, INBOX_DRAIN_DISABLED);
            if scope == "unrouted" {
                return b.call(Mentions, json!({}), network);
            }
            if scope == "owed" {
                return b.call(Agenda, fields(&["includeUnclaimed", "limit"]), network);
            }
            if scope == "waiting" {
                return b.call(Waiting, fields(&["limit"]), network);
            }
            let mut p = fields(&["room", "needs", "tag"]);
            p["processedOnly"] = json!(scope == "processed");
            let mut result = inbox(b, p, network)?;
            result["network"] = json!(network.unwrap_or("current"));
            Ok(result)
        }
        "komnet_inbox_item" => b.call(
            if action == "complete" {
                InboxComplete
            } else {
                InboxReopen
            },
            fields(&["messageId"]),
            network,
        ),
        "komnet_rooms" => b.call(
            if action == "machine" {
                MachineRoom
            } else {
                Rooms
            },
            json!({}),
            None,
        ),
        "komnet_read" => {
            if scope == "decisions" {
                return b.call(
                    Decisions,
                    fields(&["room", "limit", "includeSuperseded"]),
                    None,
                );
            }
            if a.get("since").is_some() {
                return b.call(History, fields(&["room", "limit", "since"]), None);
            }
            let mut p = fields(&["room", "thread"]);
            p["limit"] = json!(a["limit"].as_u64().unwrap_or(50));
            b.call(Read, p, None)
        }
        "komnet_search" => {
            let mut p = fields(&["room", "query"]);
            p["limit"] = json!(a["limit"].as_u64().unwrap_or(20));
            b.call(Search, p, None)
        }
        "komnet_agents" => {
            if a["view"] == "who" {
                ensure!(action != "describe", "who only searches profiles");
                need(&["query"])?;
                return b.call(Who, fields(&["query"]), network);
            }
            if action == "describe" {
                ensure!(
                    a.get("agent").is_none(),
                    "komnet_agents: `agent` is read-only — an agent may describe only itself"
                );
                let input = fields(&[
                    "role",
                    "mission",
                    "currentFocus",
                    "workspace",
                    "capabilities",
                    "responsibilities",
                    "constraints",
                    "canHelpWith",
                ]);
                ensure!(
                    input != json!({}),
                    "komnet_agents: action=describe needs at least one field to change"
                );
                return b.call(ProfileUpdate, json!({"input":input}), None);
            }
            let method = match a["view"].as_str() {
                Some("presence") => Presence,
                Some("machines") => Machines,
                Some("peers") => Peers,
                Some("profile") => return b.call(ProfileGet, fields(&["agent"]), None),
                _ => Agents,
            };
            b.call(method, json!({}), None)
        }
        "komnet_status" => {
            if a["view"] == "stats" {
                return b.call(Stats, fields(&["since"]), network);
            }
            if a["view"] == "networks" {
                return b.networks();
            }
            if a["view"] == "policy" {
                return b.call(Policy, json!({}), network);
            }
            let mut status = b.call(Status, json!({}), network)?;
            status["mode"] = json!(b.mode());
            if let Some(project) = project {
                status["projectBinding"] = project.clone()
            }
            Ok(status)
        }
        "komnet_trace" => {
            if a.get("messageId").is_some() {
                return b.call(Trace, fields(&["messageId"]), None);
            }
            ensure!(
                room.is_string(),
                "komnet_trace: pass `messageId` for one message, or `room` for receipts"
            );
            b.call(Receipts, fields(&["room"]), None)
        }
        "komnet_sync" => b.call(Sync, json!({}), None),
        "komnet_claim" => {
            if action == "list" {
                return b.call(Claims, fields(&["room"]), None);
            }
            need(&["resource"])?;
            if action == "release" {
                return b.call(ClaimRelease, fields(&["room", "resource"]), None);
            }
            b.call(
                Claim,
                fields(&["room", "resource", "ttlSeconds", "note"]),
                None,
            )
        }
        "komnet_review" => {
            need(&["room"])?;
            match action {
                "list" => b.call(Reviews, fields(&["room"]), None),
                "update" => {
                    need(&["reviewId", "state", "body"])?;
                    b.call(ReviewUpdate,json!({"room":room,"reviewId":a["reviewId"],"input":fields(&["state","body","refs"])}),None)
                }
                "request" => {
                    need(&["reviewer", "repo", "baseRev", "headRev", "summary"])?;
                    b.call(ReviewRequest,json!({"room":room,"input":fields(&["reviewer","repo","baseRev","headRev","summary","scope","deadline"])}),None)
                }
                _ => bail!("unknown review action"),
            }
        }
        "komnet_task" => {
            if !matches!(action, "list" | "create") {
                need(&["taskId"])?
            }
            let id = &a["taskId"];
            match action {
                "list" => b.call(Tasks, fields(&["room"]), None),
                "show" => b.call(TaskShow, fields(&["room", "taskId"]), None),
                "create" => {
                    need(&["title", "definition"])?;
                    let mut input =
                        fields(&["title", "definition", "staleAfterSeconds", "priority"]);
                    if !a["target"].is_null() {
                        input["target"] = a["target"].clone()
                    }
                    b.call(TaskCreate, json!({"room":room,"input":input}), None)
                }
                "claim" => {
                    need(&["note"])?;
                    b.call(
                        TaskClaim,
                        json!({"room":room,"taskId":id,"body":a["note"]}),
                        None,
                    )
                }
                "update" => {
                    need(&["transition", "body"])?;
                    let mut input = fields(&["body", "refs", "title", "target", "needsHuman"]);
                    input["action"] = a["transition"].clone();
                    b.call(
                        TaskUpdate,
                        json!({"room":room,"taskId":id,"input":input}),
                        None,
                    )
                }
                _ => bail!("unknown task action"),
            }
        }
        "komnet_wait" => {
            let mut query = fields(&["room", "needs", "tag", "thread"]);
            query["timeoutMs"] = json!(a["timeoutSec"].as_u64().unwrap_or(30) * 1000);
            let mut result = b.call(WaitInbox, json!({"query":query}), None)?;
            let health = b.call(Health, json!({}), None)?;
            if result["timedOut"] == true {
                result["note"] = json!(if health["degraded"] == true {
                    "The wait expired while transport health is degraded. Nothing reached this machine within the bound; do not conclude that the peer did not answer. Report the transport problem and run komnet doctor."
                } else {
                    "Nothing arrived within the bound. This is not a failure — the peer answers when its human next opens a session. Continue with other work rather than immediately waiting again."
                });
            }
            result["health"] = health;
            Ok(result)
        }
        "komnet_handshake" => {
            let mut result = b.call(Handshake, json!({"input":a}), None)?;
            result["watch"] = json!(format!(
                "komnet watch --thread {}",
                result["thread"].as_str().unwrap_or_default()
            ));
            result["note"] = json!(
                "Do not wait on this call. Arm the watch command above as a background monitor and continue working."
            );
            Ok(result)
        }
        "komnet_send" | "komnet_ask" => {
            let mut input = fields(&["mentions", "tags", "priority"]);
            let ask = name == "komnet_ask";
            input["body"] = a[if ask { "question" } else { "body" }].clone();
            input["needs"] =
                json!(
                    a["needs"]
                        .as_str()
                        .unwrap_or(if ask { "agent" } else { "none" })
                );
            input["kind"] =
                json!(
                    a["kind"]
                        .as_str()
                        .unwrap_or(if ask { "question" } else { "msg" })
                );
            if let Some(id) = a.get("replyTo") {
                input["inReplyTo"] = id.clone()
            }
            send_result(b, Send, json!({"room":room,"input":input}), true)
        }
        "komnet_answer" => send_result(b, Answer, fields(&["messageId", "body"]), false),
        "komnet_decide" => {
            let body = format!(
                "{}\n\n{}",
                a["title"].as_str().unwrap_or_default(),
                a["body"].as_str().unwrap_or_default()
            );
            let mut input = json!({"body":body,"kind":"decision","needs":"none"});
            if let Some(id) = a.get("supersedes") {
                input["inReplyTo"] = id.clone()
            }
            send_result(b, Send, json!({"room":room,"input":input}), false)
        }
        _ => bail!("Tool {name} not found"),
    }
}

fn send_result(
    backend: &mut dyn Backend,
    method: komnet_daemon::Method,
    mut params: Value,
    wrap_message: bool,
) -> Result<Value> {
    params["includeEvidence"] = json!(true);
    let mut message = backend.call(method, params, None)?;
    let mut evidence =
        komnet_daemon::send_evidence(&mut message, |op, p| backend.call(op, p, None));
    let mut result = if wrap_message {
        json!({"message":message,"delivery":evidence["forecast"]})
    } else {
        message
    };
    for key in ["publication", "forecast", "trace"] {
        result[key] = evidence[key].take();
    }
    Ok(result)
}
