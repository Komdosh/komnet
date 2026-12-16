//! Compaction is a two-ref transaction. The room fixes the source set first.
//! Only a durable merge on main permits the holder to prune the room.
use super::*;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod digest;
pub(crate) use digest::render_api;
mod exclusive;
mod git_steps;

fn message_id(m: &V) -> &str {
    s(&m["header"]["id"])
}
fn chronology(a: &V, b: &V) -> std::cmp::Ordering {
    millis(s(&a["header"]["ts"]))
        .cmp(&millis(s(&b["header"]["ts"])))
        .then(message_id(a).cmp(message_id(b)))
}

pub(crate) fn unresolved_messages(messages: &[V]) -> Vec<V> {
    let mut reviews = BTreeSet::new();
    let mut tasks = BTreeSet::new();
    let mut current = BTreeSet::new();
    for row in work::reduce_review_tasks(messages) {
        reviews.insert(s(&row["review"]["id"]).to_owned());
        if !wire::is_terminal_review_task_state(s(&row["review"]["state"])) {
            current.insert(s(&row["currentMessageId"]).to_owned());
        }
    }
    for row in work::reduce_tasks(messages, Utc::now().timestamp_millis()) {
        tasks.insert(s(&row["task"]["id"]).to_owned());
        if !wire::is_terminal_task_state(s(&row["task"]["state"])) {
            current.insert(s(&row["currentMessageId"]).to_owned());
        }
    }
    let answered: BTreeSet<_> = messages
        .iter()
        .filter(|m| m["header"]["kind"] == "answer")
        .filter_map(|m| m["header"]["inReplyTo"].as_str())
        .collect();
    let mut unresolved: Vec<_> = messages
        .iter()
        .filter(|m| {
            let h = &m["header"];
            current.contains(message_id(m))
                || (h["needs"] != "none"
                    && !answered.contains(message_id(m))
                    && !reviews.contains(s(&h["review"]["id"]))
                    && !tasks.contains(s(&h["task"]["id"])))
        })
        .cloned()
        .collect();
    unresolved.sort_by(chronology);
    unresolved
}

fn transaction_id(room: &str, ids: &[String]) -> String {
    let mut hash = Sha256::new();
    hash.update(room);
    hash.update([0]);
    hash.update(ids.join("\0"));
    hex::encode(&hash.finalize()[..8])
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Batch {
    period: String,
    message_ids: Vec<String>,
}

fn batches(messages: &[V]) -> Result<Vec<Batch>> {
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for m in messages {
        let date = s(&m["header"]["ts"]).parse::<DateTime<Utc>>()?;
        groups
            .entry(date.format("%Y-%m").to_string())
            .or_default()
            .push(message_id(m).to_owned());
    }
    Ok(groups
        .into_iter()
        .map(|(period, message_ids)| Batch {
            period,
            message_ids,
        })
        .collect())
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Transaction {
    v: u8,
    id: String,
    created_at: String,
    source_head: String,
    message_ids: Vec<String>,
    open_question_ids: Vec<String>,
    decision_ids: Vec<String>,
    batches: Vec<Batch>,
}

impl Transaction {
    fn new(room: &str, head: String, messages: &[V], open: &[V]) -> Result<Self> {
        let message_ids: Vec<_> = messages.iter().map(|m| message_id(m).to_owned()).collect();
        Ok(Self {
            v: 1,
            id: transaction_id(room, &message_ids),
            created_at: now(),
            source_head: head,
            message_ids,
            open_question_ids: open.iter().map(|m| message_id(m).to_owned()).collect(),
            decision_ids: messages
                .iter()
                .filter(|m| m["header"]["kind"] == "decision")
                .map(|m| message_id(m).to_owned())
                .collect(),
            batches: batches(messages)?,
        })
    }

    fn from_disk(room: &str, tree: &Path) -> Result<Option<Self>> {
        let path = transport::checked_path(tree, &wire::seal_transaction_path(room)?)?;
        if !path.try_exists()? {
            return Ok(None);
        }
        Self::parse(room, &fs::read(path)?).map(Some)
    }

    fn parse(room: &str, bytes: &[u8]) -> Result<Self> {
        let tx: Self = serde_json::from_slice(bytes).context("malformed seal transaction")?;
        ensure!(
            tx.v == 1
                && millis(&tx.created_at).is_some()
                && matches!(tx.source_head.len(), 40 | 64)
                && tx
                    .source_head
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                && !tx.message_ids.is_empty()
                && tx.message_ids.iter().all(|id| wire::is_ulid(id))
                && tx.batches.iter().all(|b| !b.message_ids.is_empty())
                && tx
                    .batches
                    .iter()
                    .flat_map(|b| &b.message_ids)
                    .eq(tx.message_ids.iter())
                && tx.message_ids.iter().collect::<BTreeSet<_>>().len() == tx.message_ids.len()
                && tx.id == transaction_id(room, &tx.message_ids),
            "inconsistent seal transaction in {room}"
        );
        tx.paths(room)?;
        Ok(tx)
    }

    fn paths(&self, room: &str) -> Result<Vec<String>> {
        self.batches
            .iter()
            .map(|b| wire::digest_path(room, &b.period, Some(&self.id)))
            .collect()
    }
}

struct Plan {
    reason: String,
    preserved: usize,
    kept: usize,
    messages: Vec<V>,
    open: Vec<V>,
    pending: Option<Transaction>,
}

impl Plan {
    fn due(&self) -> bool {
        self.pending.is_some() || !self.messages.is_empty()
    }
    fn check(&self, room: &str) -> V {
        json!({"roomId":room,"shouldSeal":self.due(),"reason":self.reason,"toSeal":self.messages,"keeping":self.kept,"preserved":self.preserved})
    }
    fn skip(&self, room: &str, reason: &str) -> V {
        json!({"roomId":room,"sealed":0,"kept":self.kept,"digest":null,"digests":[],"decisionsPromoted":0,"skipped":reason})
    }
}

struct Room<'a> {
    net: &'a Network,
    gate: Option<&'a exclusive::Gate>,
    track_delivery: bool,
    id: &'a str,
    branch: String,
    remote: String,
    tree: PathBuf,
    policy: V,
    lock_path: String,
    transaction_path: String,
}

impl<'a> Room<'a> {
    fn open(net: &'a Network, id: &'a str, overrides: &V) -> Result<Self> {
        let policy = match overrides.get(id) {
            Some(retention) => json!({
                "windowDays":retention["windowDays"],
                "windowMessages":retention["windowMessages"],
                "sealMinIntervalHours":retention["sealMinIntervalHours"],
            }),
            None => net.room_config(id)?["retention"].clone(),
        };
        let mut room = Self::with_policy(net, id, policy)?;
        room.track_delivery = true;
        Ok(room)
    }
    fn with_policy(net: &'a Network, id: &'a str, policy: V) -> Result<Self> {
        let branch = wire::room_ref(id)?;
        Ok(Self {
            net,
            gate: None,
            track_delivery: false,
            id,
            remote: format!("refs/remotes/origin/{branch}"),
            branch,
            tree: net.room(id)?,
            policy,
            lock_path: wire::seal_lock_path(id)?,
            transaction_path: wire::seal_transaction_path(id)?,
        })
    }

    fn fetch(&self, branches: &[&str]) -> Result<()> {
        let remote = self.net.cfg["networks"][&self.net.id]["remote"].as_str();
        transport::fetch_for_repo(&self.net.store(), branches, remote)
    }

    fn lease_expiry(&self) -> Result<String> {
        let mins = self.policy["lockLeaseMinutes"].as_f64().unwrap_or(15.0);
        let duration = chrono::Duration::try_milliseconds((mins * 60_000.0) as i64)
            .context("invalid lease duration")?;
        Ok(Utc::now()
            .checked_add_signed(duration)
            .context("invalid lease expiry")?
            .to_rfc3339_opts(SecondsFormat::Millis, true))
    }
    fn decide(&self) -> Result<Plan> {
        if !self.tree.try_exists()? {
            return Ok(Plan {
                reason: "room not materialised here".into(),
                preserved: 0,
                kept: 0,
                messages: vec![],
                open: vec![],
                pending: None,
            });
        }
        let mut live = self.net.live(self.id)?;
        live.sort_by(chronology);
        let all: BTreeMap<_, _> = live.iter().map(|m| (message_id(m), m)).collect();
        ensure!(
            all.len() == live.len(),
            "duplicate message id in room {}",
            self.id
        );
        if let Some(tx) = Transaction::from_disk(self.id, &self.tree)? {
            let select = |ids: &[String]| -> Vec<V> {
                ids.iter()
                    .filter_map(|id| all.get(id.as_str()).copied().cloned())
                    .collect()
            };
            let messages = select(&tx.message_ids);
            ensure!(
                messages.is_empty() || messages.len() == tx.message_ids.len(),
                "seal transaction {} is only partially pruned; refusing ambiguous recovery",
                tx.id
            );
            if !messages.is_empty() {
                ensure!(
                    batches(&messages)? == tx.batches,
                    "seal batch period mismatch"
                );
            }
            let open = select(&tx.open_question_ids);
            return Ok(Plan {
                reason: format!("resume pending seal transaction {}", tx.id),
                preserved: open.len(),
                kept: live.len() - messages.len(),
                messages,
                open,
                pending: Some(tx),
            });
        }
        let open = unresolved_messages(&live);
        let mut protected = BTreeSet::new();
        for message in &open {
            let mut cursor = Some(message);
            while let Some(m) = cursor {
                if !protected.insert(message_id(m)) {
                    break;
                }
                cursor = m["header"]["inReplyTo"]
                    .as_str()
                    .and_then(|id| all.get(id).copied());
            }
        }
        let days = self.policy["windowDays"].as_i64().unwrap_or(30);
        let limit = self.policy["windowMessages"].as_u64().unwrap_or(500) as usize;
        let cutoff = Utc::now()
            .timestamp_millis()
            .saturating_sub(days.saturating_mul(86400000));
        let aged = live
            .iter()
            .take_while(|m| millis(s(&m["header"]["ts"])).is_some_and(|ts| ts < cutoff))
            .count();
        let candidates = aged.max(live.len().saturating_sub(limit));
        let messages: Vec<_> = live[..candidates]
            .iter()
            .filter(|m| !protected.contains(message_id(m)))
            .cloned()
            .collect();
        let preserved = candidates - messages.len();
        let count = messages.len();
        let kept = live.len() - count;
        let reason = if count == 0 {
            let detail = if preserved == 0 {
                String::new()
            } else {
                format!(
                    "; {preserved} unresolved item(s) carried forward beyond the nominal window"
                )
            };
            format!("nothing safe outside the window ({kept} message(s) held{detail})")
        } else {
            let trigger = if aged > 0 {
                format!("{count} message(s) older than {days}d")
            } else {
                format!("{count} message(s) over the {limit}-message window")
            };
            if preserved == 0 {
                trigger
            } else {
                format!("{trigger}; preserving {preserved} unresolved item(s)")
            }
        };
        Ok(Plan {
            reason,
            preserved,
            kept,
            messages,
            open,
            pending: None,
        })
    }

    fn check_due(&self) -> Result<Option<V>> {
        let clock = Utc::now().timestamp_millis();
        let last = self.net.state.val(&format!("lastSealAt:{}", self.id))?;
        let hours = self.policy["sealMinIntervalHours"].as_i64().unwrap_or(24);
        if last
            .as_deref()
            .and_then(millis)
            .is_some_and(|ts| clock - ts < hours.saturating_mul(3600000))
            && (!self.tree.exists() || Transaction::from_disk(self.id, &self.tree)?.is_none())
        {
            return Ok(None);
        }
        let plan = self.decide()?;
        Ok(plan.due().then(|| plan.check(self.id)))
    }

    fn compact(&self) -> Result<V> {
        let first = {
            let _lock = self.step()?;
            self.decide()?
        };
        if !first.due() {
            return Ok(first.skip(self.id, &first.reason));
        }
        let Some(mut owner) = self.local_lease()? else {
            return Ok(first.skip(self.id, "another local worker holds the seal lock"));
        };
        let Some(lease) = self.acquire(&mut owner)? else {
            return Ok(first.skip(self.id, "another node holds the seal lock"));
        };
        let result = self.execute(&lease);
        let clear = result
            .as_ref()
            .is_ok_and(|r| r["sealed"].as_u64().is_some_and(|n| n > 0));
        if let Err(e) = self.release(&lease, clear) {
            eprintln!("[{}] could not release seal lock: {e}", self.id);
        }
        result
    }

    fn unseen_before_prune(&self, plan: &Plan) -> Result<bool> {
        let mut inbound = plan
            .messages
            .iter()
            .map(|m| &m["header"])
            .filter(|h| delivery::deliver(h, self.net.agent(), Some(self.net.machine())))
            .peekable();
        if inbound.peek().is_none() {
            return Ok(false);
        }
        let heads = self.net.state.heads()?;
        let Some(cursor) = heads.get(self.id) else {
            return Ok(true);
        };
        let changed = git(
            &self.tree,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "--diff-filter=AM",
                cursor,
                "HEAD",
                "--",
                &format!("rooms/{}/msg/", self.id),
            ],
        )?;
        let paths: BTreeSet<_> = changed.lines().collect();
        for header in inbound {
            if paths.contains(wire::message_path(header)?.as_str()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn execute(&self, lease: &Lease) -> Result<V> {
        let (plan, tx) = {
            let _guard = self.step()?;
            self.require_lease(lease)?;
            let mut plan = self.decide()?;
            if !plan.due() {
                return Ok(plan.skip(self.id, &plan.reason));
            }
            if self.track_delivery && self.unseen_before_prune(&plan)? {
                return Ok(plan.skip(self.id, "sync newly fetched deliveries before sealing"));
            }
            let tx = if let Some(tx) = plan.pending.take() {
                tx
            } else {
                let head = git(&self.tree, &["rev-parse", "HEAD"])?;
                let tx = Transaction::new(self.id, head, &plan.messages, &plan.open)?;
                self.publish_plan(&tx)?;
                tx
            };
            (plan, tx)
        };
        let paths = tx.paths(self.id)?;
        let (kept, promoted) = if plan.messages.is_empty() {
            self.fetch(&["main"])?;
            self.verify_record(&tx)?;
            (plan.kept, tx.decision_ids.len())
        } else {
            self.renew(lease)?;
            let promoted = self.publish_record(&tx, &plan, lease)?;
            self.renew(lease)?;
            let kept = self.prune(&tx, &plan, lease)?;
            (kept, promoted)
        };
        Ok(
            json!({"roomId":self.id,"sealed":tx.message_ids.len(),"kept":kept,"digest":paths.first(),
            "digests":paths,"decisionsPromoted":promoted}),
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Lease {
    v: u8,
    holder: String,
    #[serde(default)]
    token: Option<String>,
    acquired_at: String,
    expires_at: String,
}

fn after(ms: i64) -> String {
    (Utc::now() + chrono::Duration::milliseconds(ms)).to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Network {
    pub(crate) fn seal_failure(&self, room: &str) -> Result<V> {
        let val = |name: &str| -> Result<String> {
            Ok(self
                .state
                .val(&format!("{name}:{room}"))?
                .unwrap_or_default())
        };
        let failures = val("sealFailures")?.parse::<u64>().unwrap_or_default();
        if failures == 0 {
            return Ok(V::Null);
        }
        Ok(
            json!({"roomId":room,"failures":failures,"since":val("sealFailingSince")?,
            "retryAt":val("sealRetryAt")?,"reason":val("sealError")?}),
        )
    }

    fn record_seal_failure(&self, room: &str, error: &anyhow::Error) -> Result<()> {
        let last = self.seal_failure(room)?;
        let failures = last["failures"].as_u64().unwrap_or(0).saturating_add(1);
        let delay = (60000_i64 << (failures - 1).min(6)).min(3600000);
        self.state
            .set(&format!("sealFailures:{room}"), &failures.to_string())?;
        self.state
            .set(&format!("sealRetryAt:{room}"), &after(delay))?;
        self.state
            .set(&format!("sealError:{room}"), &concise(&error.to_string()))?;
        if s(&last["since"]).is_empty() {
            self.state
                .set(&format!("sealFailingSince:{room}"), &now())?;
        }
        Ok(())
    }

    pub(crate) fn seal_candidates(&self) -> Result<Vec<String>> {
        let clock = Utc::now().timestamp_millis();
        let mut candidates = Vec::new();
        for id in self.subscriptions() {
            let retry = self.state.val(&format!("sealRetryAt:{id}"))?;
            if retry
                .as_deref()
                .and_then(millis)
                .is_none_or(|ts| ts <= clock)
            {
                candidates.push(id);
            }
        }
        Ok(candidates)
    }

    pub(crate) fn seal(&self, method: &str, p: &V) -> Result<V> {
        self.seal_with_retention(method, p, &V::Null)
    }

    // Only the in-process library can supply a readRoomConfig override.
    // The daemon, CLI and MCP always use the local room policy.
    pub(crate) fn seal_with_retention(&self, method: &str, p: &V, overrides: &V) -> Result<V> {
        if method == "roomsNeedingSeal" {
            let _guard = self.lock()?;
            let mut due = vec![];
            for id in self.seal_candidates()? {
                if let Some(row) = Room::open(self, &id, overrides)?.check_due()? {
                    due.push(row);
                }
            }
            return Ok(V::Array(due));
        }
        let id = s(&p["room"]);
        let room = Room::open(self, id, overrides)?;
        if method == "sealCheck" {
            let _guard = self.lock()?;
            return Ok(room.decide()?.check(id));
        }
        let outcome = room.compact().inspect_err(|error| {
            let _ = self.record_seal_failure(id, error);
        })?;
        for key in [
            "sealFailures",
            "sealRetryAt",
            "sealError",
            "sealFailingSince",
        ] {
            self.state.set(&format!("{key}:{id}"), "")?;
        }
        if outcome["sealed"].as_u64().is_some_and(|n| n > 0) {
            let _guard = self.lock()?;
            let head = git(&room.tree, &["rev-parse", "HEAD"])?;
            // Refreshes can fast-forward across inbound messages. A deletion-only
            // seal may advance the cursor. Additions must go through normal
            // verification and delivery before we acknowledge their commit.
            if let Some(cursor) = self.state.heads()?.get(id)
                && git(
                    &room.tree,
                    &[
                        "diff",
                        "--quiet",
                        "--no-renames",
                        "--diff-filter=AM",
                        cursor,
                        &head,
                        "--",
                        &format!("rooms/{id}/msg/"),
                    ],
                )
                .is_ok()
            {
                self.state.head(id, &head)?;
            }
            self.state.set(&format!("lastSealAt:{id}"), &now())?;
        }
        Ok(outcome)
    }
}

/// The standalone Sealer takes its own policy. It operates directly on the
/// supplied layout without opening, updating or rebuilding the owner's cache.
pub(crate) fn api(method: &str, args: &[V]) -> Result<V> {
    match method {
        "begin" | "resume" | "cancel" => exclusive::handle(method, args),
        _ => standalone(method, args, None),
    }
}
fn standalone(method: &str, args: &[V], gate: Option<&exclusive::Gate>) -> Result<V> {
    let options = args.first().context("missing Sealer options")?;
    let room = wire::assert_room_id(args.get(1).and_then(V::as_str).context("missing room id")?)?;
    let id = s(&options["networkId"]);
    config::valid_network(id)?;
    let agent = wire::assert_agent_id(s(&options["agentId"]))?;
    let home = PathBuf::from(options["home"].as_str().context("missing layout home")?);
    let net = Network {
        dir: home.join("networks").join(id),
        home,
        id: id.into(),
        cfg: json!({"agent":{"id":agent},"networks":{id:{"subscriptions":[room],"remote":options["remote"]}}}),
        state: State(rusqlite::Connection::open_in_memory()?),
    };
    let mut transport = Room::with_policy(&net, room, args.get(2).cloned().unwrap_or_default())?;
    transport.gate = gate;
    if method == "hasPendingTransaction" {
        return Ok(json!(
            Transaction::from_disk(room, &transport.tree)?.is_some()
        ));
    }
    if method == "decide" {
        return Ok(transport.decide()?.check(room));
    }
    ensure!(method == "seal", "unknown Sealer method: {method}");
    if !transport.tree.try_exists()? {
        let plan = transport.decide()?;
        return Ok(plan.skip(room, &plan.reason));
    }
    if let Some(store) = options["gitDir"].as_str() {
        ensure!(
            fs::canonicalize(store)? == fs::canonicalize(net.store())?,
            "Sealer repo differs from the layout"
        );
    }
    transport.compact()
}

#[test]
fn transaction_id_matches_existing_seals() {
    let ids = [
        "01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
        "01ARZ3NDEKTSV4RRFFQ69G5FAW".to_owned(),
    ];
    assert_eq!(transaction_id("release", &ids), "0de048dbafd72bcf");
}
