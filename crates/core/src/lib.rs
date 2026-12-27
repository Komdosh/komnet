//! Shared local engine. The socket and the in-process clients use this same dispatch path.
use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{SecondsFormat, Utc};
use komnet_protocol as wire;
use serde_json::{Value as V, json};
use state::State;
use std::collections::{BTreeMap, BTreeSet};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use transport::{Lock, commit, concise, fetch, push, raw, refresh};

mod agents;
pub mod api;
mod config;
mod delivery;
pub mod git_api;
mod messages;
mod policy;
mod queries;
mod rooms;
mod seal;
mod state;
mod transport;
#[cfg(windows)]
mod windows;
pub mod work;
pub use config::{binding, config, home, resolve_network, select_network};
pub use delivery::diff_room_heads;
pub use policy::scan;
pub use transport::{
    concise as concise_failure, first_meaningful_line, git, git_path, process_alive,
};

#[derive(Debug)]
pub struct Failure(pub &'static str, pub String);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Failure {}
#[derive(Debug)]
pub struct DetailedFailure(pub Failure, pub V);
impl std::fmt::Display for DetailedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for DetailedFailure {}
impl Failure {
    fn details(self, data: V) -> anyhow::Error {
        DetailedFailure(self, data).into()
    }
}
pub fn error_code(e: &anyhow::Error) -> &'static str {
    if let Some(f) = e.downcast_ref::<Failure>() {
        f.0
    } else if let Some(d) = e.downcast_ref::<DetailedFailure>() {
        d.0.0
    } else if let Some(p) = e.downcast_ref::<wire::ProtocolError>() {
        p.code
    } else {
        "ERROR"
    }
}
fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn millis(ts: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|t| t.timestamp_millis())
}
fn s(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn arr(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn strings(v: &V) -> impl Iterator<Item = &str> {
    arr(v).iter().filter_map(V::as_str)
}
fn remove(v: &mut V, k: &str) {
    if let Some(obj) = v.as_object_mut() {
        obj.shift_remove(k);
    }
}
fn rename(v: &mut V, from: &str, to: &str) {
    if let Some(old) = v.as_object_mut().and_then(|o| o.shift_remove(from)) {
        v[to] = old;
    }
}
fn yaml(path: &Path) -> Result<V> {
    Ok(serde_yaml::from_str(&fs::read_to_string(path)?)?)
}
fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("missing parent directory")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
fn entries(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let mut paths = Vec::new();
    for x in fs::read_dir(path)? {
        let x = x?;
        if !x.file_type()?.is_symlink() {
            paths.push(x.path());
        }
    }
    paths.sort();
    Ok(paths)
}

pub struct Network {
    home: PathBuf,
    id: String,
    cfg: V,
    dir: PathBuf,
    state: State,
}
impl Network {
    pub fn open(home: &Path, network: Option<&str>) -> Result<Self> {
        let cfg = config(home)?;
        let id = config::select(&cfg, network)?;
        Self::new(home, id, cfg)
    }
    fn new(home: &Path, id: String, cfg: V) -> Result<Self> {
        config::valid_network(&id)?;
        let dir = home.join("networks").join(&id);
        fs::create_dir_all(&dir)?;
        let state = State::open(&dir.join("state.db"))?;
        Ok(Self {
            home: home.to_owned(),
            id,
            cfg,
            dir,
            state,
        })
    }
    fn agent(&self) -> &str {
        s(&self.cfg["agent"]["id"])
    }
    fn machine(&self) -> &str {
        s(&self.cfg["agent"]["machine"]["id"])
    }
    fn store(&self) -> PathBuf {
        self.dir.join("git")
    }
    fn record(&self) -> PathBuf {
        self.dir.join("net")
    }
    fn room(&self, id: &str) -> Result<PathBuf> {
        Ok(self.dir.join("rooms").join(wire::assert_room_id(id)?))
    }
    fn subscriptions(&self) -> Vec<String> {
        strings(&self.cfg["networks"][&self.id]["subscriptions"])
            .map(str::to_owned)
            .collect()
    }
    fn lock(&self) -> Result<Lock> {
        Lock::acquire(&self.dir.join("lock"))
    }
    fn require(&self, room: &str, verb: &str) -> Result<()> {
        wire::assert_room_id(room)?;
        if !self.subscriptions().iter().any(|r| r == room) {
            return Err(Failure("NOT_SUBSCRIBED",format!("cannot {verb} {room}: this agent does not subscribe to it. Join it first: komnet room join {room}")).details(json!({"room":room})));
        }
        Ok(())
    }
    pub fn call(&mut self, method: &str, p: &V) -> Result<V> {
        let room = s(&p["room"]);
        if !room.is_empty() {
            wire::assert_room_id(room)?;
        }
        match method {
            "rooms" => self.rooms(),
            "waiting" => self.waiting(p),
            "stats" => self.stats(p),
            "who" => self.who(p),
            "roomShow" => self.room_config(room),
            "machineRoom" | "roomCreate" | "roomJoin" | "roomLeave" => self.change_room(method, p),
            "agents" | "machines" | "peers" | "profileGet" | "profileUpdate" | "presence"
            | "announce" => self.agents(method, p),
            "sync" | "inbox" | "inboxComplete" | "inboxReopen" | "health" | "outbox"
            | "surroundings" | "status" | "trace" | "forecastDelivery" | "receipts"
            | "mentions" | "waitInbox" | "doctor" | "stalled" => self.delivery(method, p),
            "inboxDrain" => bail!(
                "Bulk inbox drain is disabled. Inspect with 'komnet inbox' or komnet_inbox. Reply with 'komnet answer <id>' or komnet_answer, or record handled work with 'komnet inbox complete <id>' or komnet_inbox_item (action: complete)."
            ),
            "send" | "answer" | "answerPrompt" | "answerHuman" | "handshake" | "read"
            | "search" | "history" | "decisions" => self.messages(method, p),
            "approvals" | "approve" | "approveRevoke" | "reviewRequest" | "reviewUpdate"
            | "reviews" | "taskCreate" | "taskClaim" | "taskUpdate" | "tasks" | "taskShow"
            | "agenda" | "resume" | "claim" | "claimRelease" | "claims" => self.work(method, p),
            "seal" | "sealCheck" | "roomsNeedingSeal" => self.seal(method, p),
            _ => bail!("unknown method {method}"),
        }
    }
}

pub fn dispatch(home: &Path, network: Option<&str>, method: &str, p: &V) -> Result<V> {
    match method {
        "policy" | "policyInit" => policy::local(home, method == "policyInit"),
        "init" | "networks" | "networkUse" | "agentAdd" | "agentTool" | "machineSet"
        | "projectBind" | "projectCurrent" | "projectList" | "projectUnbind" => {
            config::local(home, network, method, p)
        }
        _ => Network::open(home, network)?.call(method, p),
    }
}

#[cfg(test)]
#[path = "engine_cases.rs"]
mod engine_cases;
pub use transport::commit as write_transport_file;

pub fn pressure(messages: &[V], thread: &str, review: Option<&str>, budget: u64) -> V {
    let filtered: Vec<_> = messages
        .iter()
        .filter(|m| m["header"]["thread"] == thread)
        .cloned()
        .collect();
    let n = wire::thread_order(&filtered)
        .iter()
        .rev()
        .map(|m| &m["header"])
        .take_while(|h| h["authorKind"] != "human")
        .filter(|h| {
            review.is_none_or(|id| h["review"]["id"] == id && h["review"]["state"] == "discussing")
        })
        .count();
    json!({"consecutiveAgentMessages":n,"shouldPark":n as u64+1>=budget.max(1)})
}
