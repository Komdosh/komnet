use crate::{
    CLAIM_WIRE_KEYS, PROTOCOL_VERSION, ProtocolError, REVIEW_WIRE_KEYS, TASK_WIRE_KEYS, choice,
    claim_to_wire, is_supported_version, is_ulid, malformed, parse_claim, parse_review_task,
    parse_task, required, review_task_to_wire, strings, task_to_wire, valid_agent, valid_room,
    yaml,
};
use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, NaiveDateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

pub const MESSAGE_KINDS: &[&str] = &[
    "msg", "question", "answer", "decision", "status", "artifact", "system",
];
pub const NEEDS_VALUES: &[&str] = &["none", "agent", "human"];
pub const AUTHOR_KINDS: &[&str] = &["agent", "human"];
pub const PRIORITIES: &[&str] = &["low", "normal", "high", "blocking"];
pub const MENTION_ROOM: &str = "@room";
pub const HANDSHAKE_TAG: &str = "handshake";
pub const HANDSHAKE_ACK_TAG: &str = "handshake-ack";

static WIRE_ORDER: LazyLock<Vec<&str>> = LazyLock::new(|| {
    [
        &[
            "v",
            "id",
            "room",
            "from",
            "author_kind",
            "ts",
            "kind",
            "thread",
            "in_reply_to",
            "needs",
            "mentions",
            "priority",
            "tags",
            "refs",
        ][..],
        REVIEW_WIRE_KEYS,
        TASK_WIRE_KEYS,
        CLAIM_WIRE_KEYS,
        &["seen", "unsafe_reason", "sig"],
    ]
    .concat()
});

pub fn split_frontmatter(raw: &str) -> Result<(String, String)> {
    let text = raw.replace("\r\n", "\n");
    if !text.starts_with("---\n") {
        return Err(malformed(
            "file must begin with a '---' frontmatter delimiter",
        ));
    }
    let delimiter = text[3..]
        .find("\n---\n")
        .map(|i| i + 4)
        .ok_or_else(|| malformed("unterminated frontmatter: no closing '---'"))?;
    Ok((
        text[4..delimiter].to_owned(),
        text[delimiter + 4..].to_owned(),
    ))
}

pub fn parse_message_at(raw: &str, source: &str) -> Result<Value> {
    parse_message(raw).map_err(|mut err| {
        if let Some(e) = err.downcast_mut::<ProtocolError>()
            && e.code == "MALFORMED_MESSAGE"
        {
            e.source = Some(source.to_owned());
        }
        err
    })
}

pub fn parse_message(raw: &str) -> Result<Value> {
    let (frontmatter, body) = split_frontmatter(raw)?;
    let wire = yaml::parse(&frontmatter)?;
    if !wire.is_object() {
        return Err(malformed("frontmatter must be a YAML mapping"));
    }
    let header = from_wire(&wire)?;
    Ok(json!({"header":header,"body":body}))
}

fn timestamp_valid(s: &str) -> bool {
    DateTime::parse_from_rfc3339(s).is_ok()
        || DateTime::parse_from_rfc2822(s).is_ok()
        || s.parse::<NaiveDate>().is_ok()
        || s.parse::<NaiveDateTime>().is_ok()
}

fn from_wire(raw: &Value) -> Result<Value> {
    let v = raw["v"]
        .as_i64()
        .ok_or_else(|| malformed("header field v must be an integer"))?;
    if !is_supported_version(v) {
        return Err(ProtocolError::unsupported(v).into());
    }
    let id = required(raw, "id")?;
    if !is_ulid(id) {
        return Err(malformed(format!("header field id is not a ULID: {id}")));
    }
    let room = required(raw, "room")?;
    if !valid_room(room) {
        return Err(malformed(format!(
            "header field room is not a valid room id: {room}"
        )));
    }
    let from = required(raw, "from")?;
    if !valid_agent(from) {
        return Err(malformed(format!(
            "header field from is not a valid agent id: {from}"
        )));
    }
    let thread = required(raw, "thread")?;
    if !is_ulid(thread) {
        return Err(malformed(format!(
            "header field thread is not a ULID: {thread}"
        )));
    }
    let ts = required(raw, "ts")?;
    if !timestamp_valid(ts) {
        return Err(malformed(format!(
            "header field ts is not a valid timestamp: {ts}"
        )));
    }
    if !raw["in_reply_to"].is_null() && !raw["in_reply_to"].as_str().is_some_and(is_ulid) {
        return Err(malformed("header field in_reply_to must be a ULID"));
    }
    let mut extra = Map::new();
    for (key, value) in raw.as_object().unwrap() {
        if !WIRE_ORDER.contains(&key.as_str()) {
            extra.insert(key.clone(), value.clone());
        }
    }
    let mut header = json!({
        "v":v,"id":id,"room":room,"from":from,"authorKind":choice(raw,"author_kind",AUTHOR_KINDS)?,
        "ts":ts,"kind":choice(raw,"kind",MESSAGE_KINDS)?,"thread":thread,"needs":choice(raw,"needs",NEEDS_VALUES)?,
        "mentions":strings(raw,"mentions")?,
        "priority":if raw["priority"].is_null(){"normal"}else{choice(raw,"priority",PRIORITIES)?},
        "tags":strings(raw,"tags")?,"refs":strings(raw,"refs")?,"extra":extra
    });
    if let Some(review) = parse_review_task(raw)? {
        header["review"] = review
    }
    if let Some(task) = parse_task(raw)? {
        if header.get("review").is_some() {
            return Err(malformed(
                "a message cannot be both a review event and a task event",
            ));
        }
        header["task"] = task;
    }
    if let Some(claim) = parse_claim(raw)? {
        header["claim"] = claim
    }
    for (wire, model) in [
        ("in_reply_to", "inReplyTo"),
        ("seen", "seen"),
        ("sig", "sig"),
        ("unsafe_reason", "unsafeReason"),
    ] {
        if raw[wire].as_str().is_some_and(|s| !s.is_empty()) {
            header[model] = raw[wire].clone()
        }
    }
    Ok(header)
}

pub fn create_message(input: &Value) -> Result<Value> {
    let review = !input["review"].is_null();
    let task = !input["task"].is_null();
    let claim = !input["claim"].is_null();
    ensure!(
        !(review && task),
        "a message cannot be both a review event and a task event"
    );
    ensure!(
        !(claim && (review || task)),
        "a claim event cannot also be a task or review event"
    );
    let mut h = json!({
        "v":PROTOCOL_VERSION,"id":input["id"],"room":input["room"],"from":input["from"],
        "authorKind":input["authorKind"],"ts":input["ts"],"kind":input["kind"],"thread":input["thread"],
        "needs":input["needs"],"mentions":input["mentions"],"priority":input["priority"],
        "tags":input["tags"],"refs":input["refs"],"extra":{}
    });
    if h["ts"].is_null() {
        h["ts"] = json!(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true))
    }
    if h["thread"].is_null() {
        h["thread"] = input["id"].clone()
    }
    for key in ["mentions", "tags", "refs"] {
        if h[key].is_null() {
            h[key] = json!([])
        }
    }
    if h["priority"].is_null() {
        h["priority"] = json!("normal")
    }
    if !input["inReplyTo"].is_null() {
        h["inReplyTo"] = input["inReplyTo"].clone()
    }
    if review {
        h["review"] = input["review"].clone()
    }
    if task {
        h["task"] = parse_task(&task_to_wire(&input["task"]))?
            .ok_or_else(|| malformed("task snapshot could not be validated"))?
    }
    if claim {
        h["claim"] = parse_claim(&claim_to_wire(&input["claim"]))?
            .ok_or_else(|| malformed("claim snapshot could not be validated"))?
    }
    if !input["seen"].is_null() {
        h["seen"] = input["seen"].clone()
    }
    Ok(json!({"header":h,"body":input["body"]}))
}

fn to_wire(header: &Value) -> Result<Map<String, Value>> {
    let mut wire = header["extra"].as_object().cloned().unwrap_or_default();
    for (key, v) in header
        .as_object()
        .ok_or_else(|| malformed("message must have a header"))?
    {
        if key == "extra" || v.is_null() || v.as_array().is_some_and(Vec::is_empty) {
            continue;
        }
        let event = match key.as_str() {
            "review" => review_task_to_wire(v),
            "task" => task_to_wire(v),
            "claim" => claim_to_wire(v),
            k => {
                let name = match k {
                    "authorKind" => "author_kind",
                    "inReplyTo" => "in_reply_to",
                    "unsafeReason" => "unsafe_reason",
                    other => other,
                };
                wire.insert(name.into(), v.clone());
                continue;
            }
        };
        wire.extend(event.as_object().unwrap().clone());
    }
    Ok(wire)
}

/// The reference sorts keys as UTF-16 code units, including extension keys.
fn emit(header: &Value, signing: bool) -> Result<String> {
    let mut wire = to_wire(header)?;
    if signing {
        wire.shift_remove("sig");
    }
    let mut ordered = Map::new();
    if !signing {
        for k in WIRE_ORDER.iter() {
            if let Some(v) = wire.shift_remove(*k) {
                ordered.insert((*k).into(), v);
            }
        }
    }
    let mut rest: Vec<_> = wire.into_iter().collect();
    rest.sort_by(|(x, _), (y, _)| x.encode_utf16().cmp(y.encode_utf16()));
    ordered.extend(rest);
    yaml::emit(ordered)
}

fn body(message: &Value) -> Result<&str> {
    message["body"]
        .as_str()
        .ok_or_else(|| malformed("message body must be a string"))
}

pub fn serialize_message(message: &Value) -> Result<String> {
    let yaml = emit(&message["header"], false)?;
    let body = body(message)?;
    let lf = if body.ends_with('\n') { "" } else { "\n" };
    Ok(format!("---\n{yaml}---\n{body}{lf}"))
}

/// Includes the body exactly as supplied. A producer must normalize its final
/// newline before signing if the same bytes will later be written to disk.
pub fn canonical_form(message: &Value) -> Result<String> {
    Ok(format!(
        "{}\n{}",
        emit(&message["header"], true)?,
        body(message)?
    ))
}
