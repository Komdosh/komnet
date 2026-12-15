use crate::ProtocolError;
use anyhow::{Result, ensure};
use chrono::Utc;
use regex::Regex;
use std::{
    cmp::Ordering,
    sync::{LazyLock, Mutex},
};
use unicode_normalization::UnicodeNormalization;

pub const ULID_LENGTH: usize = 26;
pub const MAX_ULID_TIME: u64 = (1 << 48) - 1;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const RANDOM_MASK: u128 = (1 << 80) - 1;

#[derive(Default)]
pub struct UlidGenerator {
    last: Option<u128>,
}

impl UlidGenerator {
    pub fn mint(&mut self, now: u64) -> Result<String> {
        ensure!(now <= MAX_ULID_TIME, "ulid: timestamp {now} out of range");
        let time = (now as u128) << 80;
        let id = match self.last {
            Some(last) if last >= time => {
                ensure!(
                    last & RANDOM_MASK != RANDOM_MASK,
                    "ulid: random component overflowed within a single millisecond"
                );
                last + 1
            }
            _ => time | (rand::random::<u128>() & RANDOM_MASK),
        };
        self.last = Some(id);
        Ok((0..ULID_LENGTH)
            .rev()
            .map(|pos| ALPHABET[((id >> (pos * 5)) & 31) as usize] as char)
            .collect())
    }
}

pub fn ulid_at(now: u64) -> Result<String> {
    static GEN: Mutex<UlidGenerator> = Mutex::new(UlidGenerator { last: None });
    GEN.lock().unwrap_or_else(|e| e.into_inner()).mint(now)
}

pub fn ulid() -> String {
    ulid_at(Utc::now().timestamp_millis().max(0) as u64)
        .expect("ULID timestamp or randomness exhausted")
}

pub fn is_ulid(s: &str) -> bool {
    s.len() == ULID_LENGTH && s.as_bytes().iter().all(|c| ALPHABET.contains(c))
}

pub fn ulid_time(s: &str) -> Result<u64> {
    ensure!(is_ulid(s), "not a ULID: {s:?}");
    Ok(s.bytes().take(10).fold(0, |t, c| {
        t * 32 + ALPHABET.iter().position(|v| *v == c).unwrap() as u64
    }))
}

pub fn compare_ulid(a: &str, b: &str) -> Ordering {
    a.cmp(b)
}

const ROOM_RULE: &str = r"^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$";
const AGENT_RULE: &str = r"^[a-z0-9](?:[a-z0-9._-]{0,38}[a-z0-9])?$";
const RESERVED: &[&str] = &["head", "main", "master", "komnet", "refs"];
pub(crate) static ROOM: LazyLock<Regex> = LazyLock::new(|| Regex::new(ROOM_RULE).unwrap());
static AGENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(AGENT_RULE).unwrap());

pub fn valid_room(id: &str) -> bool {
    ROOM.is_match(id) && !RESERVED.contains(&id)
}
pub fn valid_agent(id: &str) -> bool {
    AGENT.is_match(id)
}
pub use valid_agent as is_agent_id;
pub use valid_agent as is_machine_id;
pub use valid_room as is_room_id;

fn invalid(kind: &str, value: &str, rule: &str) -> anyhow::Error {
    ProtocolError::new(
        "INVALID_IDENTIFIER",
        format!(
            "invalid {kind} id {}: must match {rule}",
            serde_json::Value::from(value)
        ),
    )
    .into()
}

pub fn assert_room_id(id: &str) -> Result<&str> {
    if !ROOM.is_match(id) {
        return Err(invalid("room", id, ROOM_RULE));
    }
    if RESERVED.contains(&id) {
        return Err(invalid(
            "room",
            id,
            &format!("a name other than: {}", RESERVED.join(", ")),
        ));
    }
    Ok(id)
}

pub fn assert_agent_id(id: &str) -> Result<&str> {
    valid_agent(id)
        .then_some(id)
        .ok_or_else(|| invalid("agent", id, AGENT_RULE))
}
pub fn assert_machine_id(id: &str) -> Result<&str> {
    valid_agent(id)
        .then_some(id)
        .ok_or_else(|| invalid("machine", id, AGENT_RULE))
}

pub fn slugify(text: &str, max_len: usize) -> Option<String> {
    let mut slug = String::new();
    for c in text
        .nfkd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
    {
        if slug.len() >= max_len {
            break;
        }
        if c.is_ascii_alphanumeric() {
            slug.push(c)
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-')
        }
    }
    if slug.ends_with('-') {
        slug.pop();
    }
    (!slug.is_empty()).then_some(slug)
}

pub const MENTION_MACHINE_PREFIX: &str = "machine:";
pub fn machine_mention(machine: &str) -> Result<String> {
    Ok(format!(
        "{MENTION_MACHINE_PREFIX}{}",
        assert_machine_id(machine)?
    ))
}
pub fn machine_from_token(token: &str) -> Option<&str> {
    token
        .strip_prefix(MENTION_MACHINE_PREFIX)
        .filter(|id| valid_agent(id))
}
pub fn is_machine_token(token: &str) -> bool {
    machine_from_token(token).is_some()
}
pub fn machine_room_id(machine: &str) -> Result<String> {
    let slug = slugify(assert_machine_id(machine)?, 63).unwrap_or_else(|| "machine".into());
    Ok(if valid_room(&slug) {
        slug
    } else {
        format!("machine-{slug}")
    })
}
