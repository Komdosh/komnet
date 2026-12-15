//! Event snapshots are pure functions of the wire fields. Transition checks
//! never consult a local roster or grant access to repositories.
mod review;
mod task;
use crate::{ProtocolError, choice, is_ulid, malformed, required, valid_agent};
use anyhow::Result;
use regex::Regex;
pub use review::*;
use serde_json::{Value, json};
use std::sync::LazyLock;
pub use task::*;

pub const CLAIM_ACTIONS: &[&str] = &["held", "released"];
pub const DEFAULT_CLAIM_TTL_SECONDS: u64 = 900;
pub const CLAIM_WIRE_KEYS: &[&str] = &[
    "claim_id",
    "claim_resource",
    "claim_action",
    "claim_holder",
    "claim_ttl_seconds",
];

pub fn is_resource_name(s: &str) -> bool {
    static RESOURCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:/-]{0,119}$").unwrap());
    RESOURCE.is_match(s) && !s.contains("..")
}
pub fn is_claim_action(action: &str) -> bool {
    CLAIM_ACTIONS.contains(&action)
}

fn has_fields(raw: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|k| !raw[*k].is_null())
}

fn event_id<'a>(raw: &'a Value, k: &str) -> Result<&'a str> {
    let id = required(raw, k)?;
    if !is_ulid(id) {
        return Err(malformed(format!("header field {k} is not a ULID: {id}")));
    }
    Ok(id)
}

fn bounded(raw: &Value, k: &str, min: u64, max: u64) -> Result<u64> {
    raw[k]
        .as_u64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| {
            malformed(format!(
                "header field {k} must be an integer from {min} to {max}"
            ))
        })
}

fn copy_optional(from: &Value, out: &mut Value, fields: &[(&str, &str)]) {
    for &(k, dest) in fields {
        if !from[k].is_null() {
            out[dest] = from[k].clone()
        }
    }
}

fn transition(code: &'static str, condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(ProtocolError::new(code, message).into())
    }
}

pub fn create_claim(input: &Value) -> Result<Value> {
    let mut raw = claim_to_wire(input);
    if raw["claim_action"].is_null() {
        raw["claim_action"] = json!("held");
    }
    if raw["claim_ttl_seconds"].is_null() {
        raw["claim_ttl_seconds"] = json!(DEFAULT_CLAIM_TTL_SECONDS);
    }
    parse_claim(&raw)?.ok_or_else(|| malformed("claim snapshot could not be validated"))
}

pub fn parse_claim(raw: &Value) -> Result<Option<Value>> {
    if !has_fields(raw, CLAIM_WIRE_KEYS) {
        return Ok(None);
    }
    if !raw["claim_id"].as_str().is_some_and(is_ulid) {
        return Err(malformed("header field claim_id must be a ULID"));
    }
    if !raw["claim_resource"].as_str().is_some_and(is_resource_name) {
        return Err(malformed(format!(
            "header field claim_resource must be a short name of [a-z0-9._:/-], got {}",
            raw["claim_resource"]
        )));
    }
    let action = choice(raw, "claim_action", CLAIM_ACTIONS)?;
    if !raw["claim_holder"].as_str().is_some_and(valid_agent) {
        return Err(malformed(
            "header field claim_holder must be a valid agent id",
        ));
    }
    let ttl = bounded(raw, "claim_ttl_seconds", 30, 86400)?;
    Ok(Some(
        json!({"id":raw["claim_id"],"resource":raw["claim_resource"],"action":action,"holder":raw["claim_holder"],"ttlSeconds":ttl}),
    ))
}

pub fn claim_to_wire(claim: &Value) -> Value {
    json!({"claim_id":claim["id"],"claim_resource":claim["resource"],"claim_action":claim["action"],"claim_holder":claim["holder"],"claim_ttl_seconds":claim["ttlSeconds"]})
}
