use super::*;
pub(crate) mod evidence;
pub(crate) mod sync;

pub fn diff_room_heads(
    known: &BTreeMap<String, String>,
    remote: &BTreeMap<String, String>,
    subscribed: &BTreeSet<String>,
) -> V {
    let mut changed = vec![];
    let mut unsubscribed = vec![];
    for (room, head) in remote {
        if !subscribed.contains(room) {
            unsubscribed.push(room)
        } else if known.get(room) != Some(head) {
            changed.push(json!({"roomId":room,"from":known.get(room),"to":head}))
        }
    }
    let vanished: Vec<_> = known
        .keys()
        .filter(|room| subscribed.contains(*room) && !remote.contains_key(*room))
        .collect();
    json!({"changed":changed,"vanished":vanished,"unsubscribed":unsubscribed})
}
pub(crate) fn wait_timeout(q: &V) -> u64 {
    q["timeoutMs"]
        .as_i64()
        .unwrap_or(30_000)
        .clamp(1000, 60_000) as u64
}
fn ahead(repo: &Path, branch: &str) -> Result<u64> {
    let local = format!("refs/heads/{branch}");
    let range = format!("refs/remotes/origin/{branch}..{local}");
    Ok(git(repo, &["rev-list", "--count", &range])
        .or_else(|_| git(repo, &["rev-list", "--count", &local]))?
        .parse()?)
}
pub(crate) fn deliver(h: &V, agent: &str, machine: Option<&str>) -> bool {
    h["from"] != agent
        && (wire::is_addressed_to(h, agent, true, machine)
            || h["needs"] == "human" && arr(&h["mentions"]).is_empty())
}
fn files(dir: &Path, out: &mut Vec<V>) -> Result<()> {
    for path in entries(dir)? {
        if path.is_dir() && !path.ends_with("objects") {
            files(&path, out)?;
        }
        if path.extension().is_some_and(|x| x == "lock") && path.is_file() {
            let md = path.metadata()?;
            let age = md.modified()?.elapsed().unwrap_or_default().as_millis() as u64;
            out.push(json!({"path":path,"ageMs":age,"bytes":md.len(),"stale":age>=600_000}));
        }
    }
    Ok(())
}
impl Network {
    pub(crate) fn room_ahead(&self, room: &str) -> Result<u64> {
        let tree = self.room(room)?;
        let store = self.store();
        let branch = format!("room/{room}");
        // A subscription can predate the first local checkout.
        let local = format!("refs/heads/{branch}");
        if !tree.try_exists()? && git(&store, &["for-each-ref", &local])?.is_empty() {
            return Ok(0);
        }
        ahead(&store, &branch)
    }
    fn outbox(&self) -> Result<Vec<V>> {
        let mut out = vec![];
        for room in self.subscriptions() {
            let count = self.room_ahead(&room)?;
            if count > 0 {
                out.push(json!({"roomId":room,"ahead":count,"since":self.state.val(&format!("queuedSince:{room}"))?,"reason":self.state.val(&format!("queuedReason:{room}"))?}));
            }
        }
        Ok(out)
    }
    fn surroundings(&self) -> Result<V> {
        let rooms = self.state.json("seenRooms", json!({}))?;
        let threads = self.state.json("startedThreads", json!([]))?;
        let subs = self.subscriptions();
        let rooms = rooms
            .as_object()
            .into_iter()
            .flat_map(|x| x.keys())
            .filter(|id| !subs.contains(*id))
            .collect::<BTreeSet<_>>();
        let threads = arr(&threads)
            .iter()
            .filter(|x| subs.iter().any(|id| x["room"] == *id))
            .collect::<Vec<_>>();
        Ok(json!({"rooms":rooms,"threads":threads}))
    }
    fn status(&self) -> Result<V> {
        let peers = self.agents("peers", &V::Null)?;
        let agenda = self.agenda(&json!({}))?;
        let pending = self.state.inbox(&V::Null)?;
        Ok(
            json!({"networkId":self.id,"remote":self.cfg["networks"][&self.id]["remote"],"agentId":self.agent(),
 "machine":{"id":self.machine(),"label":self.cfg["agent"]["machine"]["label"],"peers":arr(&peers).len(),"livePeers":arr(&peers).iter().filter(|x|x["status"]=="live").count(),"room":wire::machine_room_id(self.machine())?},
 "subscriptions":self.subscriptions(),"pending":pending.len(),"pendingHuman":pending.iter().filter(|x|x["needs"]=="human").count(),
 "queued":self.outbox()?.iter().filter_map(|x|x["ahead"].as_u64()).sum::<u64>(),"lastSyncAt":self.state.val("lastSyncAt")?,
 "heads":self.state.heads()?,"tasks":agenda["counts"],"surroundings":self.surroundings()?,"attention":work::attention(&pending,&agenda["inFlightThreads"]),"health":self.state.health()?}),
        )
    }
    pub(crate) fn inspect(&self, p: &V, publish: bool) -> Result<Vec<V>> {
        if let Some(room) = p["room"].as_str() {
            self.require(room, "read the inbox for")?;
        }
        let rows = self.state.inbox(p)?;
        if p["preview"] != true && !rows.is_empty() {
            let ids: Vec<_> = rows.iter().map(|x| s(&x["id"])).collect();
            self.state.0.execute("INSERT OR IGNORE INTO meta(key,value) SELECT 'viewed:'||value,'' FROM json_each(?)",[serde_json::to_string(&ids)?])?;
            if publish {
                for room in rows.iter().map(|x| s(&x["room"])).collect::<BTreeSet<_>>() {
                    let _ = self.receipt(room);
                }
            }
        }
        Ok(rows)
    }
    fn wait(&self, q: &V) -> Result<V> {
        self.wait_while(q, || true)
    }
    pub fn wait_while(&self, q: &V, active: impl Fn() -> bool) -> Result<V> {
        let timeout = wait_timeout(q);
        let poll = q["pollMs"].as_u64().unwrap_or(3000).max(500).min(timeout);
        let start = Instant::now();
        let deadline = start + Duration::from_millis(timeout);
        loop {
            for refresh in [false, true] {
                ensure!(active(), "inbox wait cancelled");
                if refresh {
                    let _ = self.sync();
                }
                let found = self.inspect(q, true)?;
                if !found.is_empty() {
                    return Ok(
                        json!({"items":found,"timedOut":false,"waitedMs":if refresh{start.elapsed().as_millis() as u64}else{0}}),
                    );
                }
                if Instant::now() >= deadline {
                    return Ok(json!({"items":[],"timedOut":true,"waitedMs":timeout}));
                }
            }
            let wake = deadline.min(Instant::now() + Duration::from_millis(poll));
            while Instant::now() < wake {
                ensure!(active(), "inbox wait cancelled");
                thread::sleep(
                    Duration::from_millis(100).min(wake.saturating_duration_since(Instant::now())),
                );
            }
        }
    }
    pub(crate) fn stage(&self) -> Result<()> {
        let path = self.home.join("inbox").join(self.agent());
        fs::create_dir_all(&path)?;
        for x in self.state.inbox(&V::Null)? {
            let room = wire::assert_room_id(s(&x["room"]))?;
            let id = s(&x["id"]);
            ensure!(wire::is_ulid(id), "invalid inbox ID");
            let file = path.join(format!("{room}--{id}.md"));
            if file.exists() {
                continue;
            }
            let doc = format!(
                "# {room} · {}\n\n- id: {id}\n- kind: {}\n- needs: {}\n- priority: {}\n- sent: {}\n\n---\n\n{}\n",
                s(&x["from"]),
                s(&x["kind"]),
                s(&x["needs"]),
                s(&x["priority"]),
                s(&x["ts"]),
                s(&x["body"])
            );
            atomic(&file, doc.as_bytes())?;
        }
        Ok(())
    }
    fn inspection(&self) -> Result<V> {
        let mut locks = vec![];
        files(&self.store(), &mut locks)?;
        let mut failures = vec![];
        for r in self.subscriptions() {
            let f = self.seal_failure(&r)?;
            if f.is_object() {
                failures.push(f);
            }
        }
        Ok(
            json!({"gitLocks":locks,"worktrees":self.worktrees()?,"networkLock":Lock::inspect(&self.dir.join("lock"))?,"sealFailures":failures,"health":self.state.health()?}),
        )
    }
    pub(crate) fn delivery(&self, method: &str, p: &V) -> Result<V> {
        let id = s(&p["messageId"]);
        let room = s(&p["room"]);
        match method {
            "doctor" => self.inspection(),
            "status" => self.status(),
            "surroundings" => self.surroundings(),
            "outbox" => Ok(json!(self.outbox()?)),
            "sync" => self.sync(),
            "health" => self.state.health(),
            "inbox" => Ok(json!(self.inspect(p, true)?)),
            "waitInbox" => self.wait(&p["query"]),
            "receipts" => Ok(json!(self.receipts(room)?)),
            "trace" => self.trace(id),
            "mentions" => self.mentions(),
            "forecastDelivery" => self.forecast(room, &p["agents"]),
            "stalled" => {
                let _l = self.lock()?;
                let old = self.state.json("notifiedStalledTasks", json!([]))?;
                self.state
                    .set("notifiedStalledTasks", &p["current"].to_string())?;
                Ok(old)
            }
            "inboxComplete" | "inboxReopen" => {
                let x = self.item(id)?;
                ensure!(
                    x["needs"] != "human",
                    "message {id} needs a human decision. Use the human relay flow: komnet answer {id} \"<their words>\" --as-human."
                );
                let changed = self.state.complete(id, method == "inboxReopen", false)?;
                self.stage()?;
                Ok(json!({"id":id,"changed":changed}))
            }
            _ => bail!("unknown delivery operation"),
        }
    }
}

#[cfg(test)]
#[path = "delivery_cases.rs"]
mod delivery_cases;
