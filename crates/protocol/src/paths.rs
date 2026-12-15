use crate::{assert_agent_id, assert_room_id, ids::ROOM, is_ulid, required, valid_agent};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub const NET_MANIFEST_PATH: &str = ".komnet/net.yaml";
pub const POLICY_PATH: &str = ".komnet/policy.yaml";
pub const ALLOWED_SIGNERS_PATH: &str = ".komnet/allowed_signers";
pub const MAIN_REF: &str = "main";
pub const ROOM_REF_GLOB: &str = "refs/heads/room/*";
pub const ULID_TAIL_LENGTH: usize = 10;

pub fn room_ref(id: &str) -> Result<String> {
    Ok(format!("room/{}", assert_room_id(id)?))
}
pub fn room_id_from_ref(name: &str) -> Option<&str> {
    name.strip_prefix("refs/heads/")
        .unwrap_or(name)
        .strip_prefix("room/")
        .filter(|s| ROOM.is_match(s))
}

pub fn room_dir(room: &str) -> Result<String> {
    Ok(format!("rooms/{}", assert_room_id(room)?))
}
pub fn room_config_path(room: &str) -> Result<String> {
    Ok(format!("{}/room.yaml", room_dir(room)?))
}
pub fn seal_lock_path(room: &str) -> Result<String> {
    Ok(format!("{}/.seal/lock.json", room_dir(room)?))
}
pub fn seal_transaction_path(room: &str) -> Result<String> {
    Ok(format!("{}/.seal/transaction.json", room_dir(room)?))
}
pub fn receipt_path(room: &str, agent: &str) -> Result<String> {
    Ok(format!(
        "{}/receipts/{}.json",
        room_dir(room)?,
        assert_agent_id(agent)?
    ))
}
pub fn agent_card_path(agent: &str) -> Result<String> {
    Ok(format!("agents/{}.yaml", assert_agent_id(agent)?))
}
pub fn agent_profile_path(agent: &str) -> Result<String> {
    Ok(format!(
        "rooms/komnet/profiles/{}.md",
        assert_agent_id(agent)?
    ))
}

pub fn digest_path(room: &str, period: &str, seal: Option<&str>) -> Result<String> {
    static PERIOD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]{4}-[0-9]{2}$").unwrap());
    ensure!(
        PERIOD.is_match(period),
        "digest period must be YYYY-MM, got {period:?}"
    );
    let suffix = if let Some(id) = seal {
        ensure!(
            id.len() == 16
                && id
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "digest seal id must be 16 lowercase hex characters, got {id:?}"
        );
        format!("-{id}")
    } else {
        String::new()
    };
    Ok(format!("{}/digest/{period}{suffix}.md", room_dir(room)?))
}

pub fn decision_path(room: &str, seq: u64, slug: &str) -> Result<String> {
    ensure!(
        seq != 0,
        "decision sequence must be a positive integer, got {seq}"
    );
    ensure!(
        !slug.contains(['/', '\\', '\0']),
        "decision slug must be a path component"
    );
    Ok(format!("{}/decisions/{seq:04}-{slug}.md", room_dir(room)?))
}

pub fn message_dir(room: &str, ts: DateTime<Utc>) -> Result<String> {
    Ok(format!("{}/msg/{}", room_dir(room)?, ts.format("%Y/%m/%d")))
}
pub fn compact_timestamp(ts: DateTime<Utc>) -> String {
    ts.format("%Y%m%dT%H%M%SZ").to_string()
}

fn filename(header: &Value, ts: DateTime<Utc>) -> Result<String> {
    let agent = assert_agent_id(required(header, "from")?)?;
    let id = required(header, "id")?;
    ensure!(is_ulid(id), "header field id is not a ULID: {id}");
    let tail = &id[id.len() - ULID_TAIL_LENGTH..];
    Ok(format!("{}-{agent}-{tail}.md", compact_timestamp(ts)))
}

pub fn message_filename(header: &Value) -> Result<String> {
    filename(header, required(header, "ts")?.parse()?)
}

pub fn message_path(header: &Value) -> Result<String> {
    let ts = required(header, "ts")?.parse()?;
    Ok(format!(
        "{}/{}",
        message_dir(required(header, "room")?, ts)?,
        filename(header, ts)?
    ))
}

static MESSAGE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^rooms/([a-z0-9-]+)/msg/([0-9]{4})/([0-9]{2})/([0-9]{2})/([0-9]{8}T[0-9]{6}Z)-([a-z0-9._-]+)-([0-9A-HJKMNP-TV-Z]{10})\.md$"
).unwrap()
});

pub fn parse_message_path(path: &str) -> Option<Value> {
    let m = MESSAGE_PATH.captures(path)?;
    Some(
        json!({"room":&m[1],"year":&m[2],"month":&m[3],"day":&m[4],"timestamp":&m[5],"agentId":&m[6],"ulidTail":&m[7]}),
    )
}
pub fn is_message_path(path: &str) -> bool {
    MESSAGE_PATH.is_match(path)
}

pub fn may_modify(path: &str, agent: &str) -> bool {
    if !valid_agent(agent) {
        return false;
    }
    if path == format!("agents/{agent}.yaml") || path == format!("rooms/komnet/profiles/{agent}.md")
    {
        return true;
    }
    let Some(room) = path
        .strip_prefix("rooms/")
        .and_then(|s| s.strip_suffix(&format!("/receipts/{agent}.json")))
    else {
        return false;
    };
    !room.is_empty()
        && room
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
