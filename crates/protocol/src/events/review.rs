use super::{copy_optional, event_id, has_fields, transition};
use crate::{choice, malformed, required, strings, valid_agent};
use anyhow::{Result, ensure};
use chrono::DateTime;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub const REVIEW_TASK_STATES: &[&str] = &[
    "requested",
    "claimed",
    "reviewing",
    "reported",
    "discussing",
    "needs_human",
    "completed",
    "blocked",
    "expired",
    "cancelled",
];
pub const TERMINAL_REVIEW_TASK_STATES: &[&str] = &["completed", "expired", "cancelled"];
pub const REVIEW_WIRE_KEYS: &[&str] = &[
    "review_id",
    "review_state",
    "review_requester",
    "review_reviewer",
    "review_repo",
    "review_base_rev",
    "review_head_rev",
    "review_scope",
    "review_deadline",
];

pub fn is_review_task_state(s: &str) -> bool {
    REVIEW_TASK_STATES.contains(&s)
}
pub fn is_terminal_review_task_state(s: &str) -> bool {
    TERMINAL_REVIEW_TASK_STATES.contains(&s)
}
pub fn is_review_wire_key(s: &str) -> bool {
    REVIEW_WIRE_KEYS.contains(&s)
}

pub fn is_canonical_repository_id(s: &str) -> bool {
    static REPO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9.-]*/[A-Za-z0-9._/-]+$").unwrap());
    REPO.is_match(s) && !s.contains("..")
}

pub fn assert_canonical_repository_id(repo: &str) -> Result<&str> {
    ensure!(
        is_canonical_repository_id(repo),
        "repository id must be canonical host/owner/repository, for example github.com/acme/payments"
    );
    Ok(repo)
}

pub fn review_task_to_wire(review: &Value) -> Value {
    let mut raw = json!({"review_id":review["id"],"review_state":review["state"],"review_requester":review["requester"],"review_reviewer":review["reviewer"],"review_repo":review["repo"],"review_base_rev":review["baseRev"],"review_head_rev":review["headRev"]});
    if !review["scope"].as_array().is_some_and(Vec::is_empty) {
        copy_optional(review, &mut raw, &[("scope", "review_scope")])
    }
    copy_optional(review, &mut raw, &[("deadline", "review_deadline")]);
    raw
}

pub fn create_review_task(input: &Value) -> Result<Value> {
    let mut raw = review_task_to_wire(input);
    raw["review_state"] = json!("requested");
    parse_review_task(&raw)?.ok_or_else(|| malformed("review snapshot could not be validated"))
}

fn revision(raw: &Value, key: &str) -> Result<String> {
    let rev = required(raw, key)?;
    if !matches!(rev.len(), 40 | 64) || !rev.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(malformed(format!(
            "header field {key} must be a full 40- or 64-character git object id"
        )));
    }
    Ok(rev.to_ascii_lowercase())
}

pub fn parse_review_task(raw: &Value) -> Result<Option<Value>> {
    if !has_fields(raw, REVIEW_WIRE_KEYS) {
        return Ok(None);
    }
    let id = event_id(raw, "review_id")?;
    let state = choice(raw, "review_state", REVIEW_TASK_STATES)?;
    let requester = required(raw, "review_requester")?;
    let reviewer = required(raw, "review_reviewer")?;
    if !valid_agent(requester) || !valid_agent(reviewer) {
        return Err(malformed(
            "header fields review_requester and review_reviewer must be valid agent ids",
        ));
    }
    if requester == reviewer {
        return Err(malformed(
            "review_requester and review_reviewer must identify different agents",
        ));
    }
    let repo = required(raw, "review_repo")?;
    if !is_canonical_repository_id(repo) {
        return Err(malformed(
            "header field review_repo must be a canonical repository id such as github.com/acme/payments",
        ));
    }
    let base = revision(raw, "review_base_rev")?;
    let head = revision(raw, "review_head_rev")?;
    let scope = strings(raw, "review_scope")?;
    for path in scope.as_array().unwrap().iter().filter_map(Value::as_str) {
        if path.is_empty()
            || path.starts_with('/')
            || path.contains('\\')
            || path.split('/').any(|p| p == "..")
        {
            return Err(malformed(
                "header field review_scope must contain non-empty repository-relative paths",
            ));
        }
    }
    let mut review = json!({"id":id,"state":state,"requester":requester,"reviewer":reviewer,"repo":repo,"baseRev":base,"headRev":head,"scope":scope});
    if !raw["review_deadline"].is_null() {
        let deadline = raw["review_deadline"]
            .as_str()
            .ok_or_else(|| malformed("header field review_deadline must be a string"))?;
        if !deadline.ends_with('Z') || DateTime::parse_from_rfc3339(deadline).is_err() {
            return Err(malformed(
                "header field review_deadline must be an RFC 3339 UTC timestamp",
            ));
        }
        review["deadline"] = json!(deadline);
    }
    Ok(Some(review))
}

fn check(condition: bool, msg: impl Into<String>) -> Result<()> {
    transition("INVALID_REVIEW_TRANSITION", condition, msg)
}

pub fn assert_initial_review_task(review: &Value, author: &str) -> Result<()> {
    check(
        review["state"] == "requested",
        "the first review event must have state 'requested'",
    )?;
    check(
        review["requester"] == author,
        "only the declared requester can create a review task",
    )
}

pub fn assert_review_transition(before: &Value, after: &Value, author: &str) -> Result<()> {
    check(
        [
            "id",
            "requester",
            "reviewer",
            "repo",
            "baseRev",
            "headRev",
            "deadline",
            "scope",
        ]
        .iter()
        .all(|k| before[*k] == after[*k]),
        "review repository, revisions, scope, participants, and deadline are immutable",
    )?;
    let previous = before["state"].as_str().unwrap_or_default();
    let next = after["state"].as_str().unwrap_or_default();
    let allowed: &[&str] = match previous {
        "requested" => &[
            "claimed",
            "reviewing",
            "reported",
            "discussing",
            "needs_human",
            "blocked",
            "expired",
            "cancelled",
        ],
        "claimed" => &[
            "reviewing",
            "reported",
            "discussing",
            "needs_human",
            "blocked",
            "expired",
            "cancelled",
        ],
        "reviewing" => &[
            "reported",
            "discussing",
            "needs_human",
            "blocked",
            "expired",
            "cancelled",
        ],
        "reported" => &[
            "discussing",
            "needs_human",
            "completed",
            "expired",
            "cancelled",
        ],
        "discussing" => &[
            "discussing",
            "reported",
            "needs_human",
            "completed",
            "blocked",
            "expired",
            "cancelled",
        ],
        "needs_human" => &["discussing", "completed", "expired", "cancelled"],
        "blocked" => &["requested", "expired", "cancelled"],
        _ => &[],
    };
    check(
        allowed.contains(&next),
        format!("review state cannot move from '{previous}' to '{next}'"),
    )?;
    let role = match next {
        "requested" | "completed" | "expired" | "cancelled" => "requester",
        "claimed" | "reviewing" | "reported" | "blocked" => "reviewer",
        _ => {
            return check(
                before["requester"] == author || before["reviewer"] == author,
                format!("only review participants may set state '{next}'"),
            );
        }
    };
    let expected = before[role].as_str().unwrap_or_default();
    check(
        author == expected,
        format!("only review {role} {expected} may set state '{next}'"),
    )
}
