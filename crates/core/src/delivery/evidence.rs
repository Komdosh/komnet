use super::*;
fn read_receipt(path: &Path) -> Result<V> {
    parse_receipt(&fs::read_to_string(path)?)
}
pub(crate) fn parse_receipt(raw: &str) -> Result<V> {
    let mut v: V = serde_json::from_str(raw)?;
    wire::assert_agent_id(s(&v["agent"]))?;
    wire::assert_room_id(s(&v["room"]))?;
    for (wire, model) in [
        ("read_through", "readThrough"),
        ("read_ids", "readIds"),
        ("updated_at", "updatedAt"),
    ] {
        rename(&mut v, wire, model);
    }
    if !wire::is_ulid(s(&v["readThrough"])) {
        v["readThrough"] = V::Null;
    }
    if let Some(ids) = v["readIds"].as_array_mut() {
        ids.retain(|x| wire::is_ulid(s(x)));
    }
    Ok(v)
}
impl Network {
    pub(crate) fn receipt(&self, room: &str) -> Result<bool> {
        wire::assert_room_id(room)?;
        let _lock = self.lock()?;
        let record = self.record();
        let agent = self.agent();
        let rel = format!("rooms/{room}/receipts/{agent}.json");
        let path = transport::checked_path(&record, &rel)?;
        let old = read_receipt(&path).unwrap_or_default();
        let mut ids: BTreeSet<_> = strings(&old["readIds"]).map(str::to_owned).collect();
        let before = ids.len();
        ids.extend(self.state.viewed(room)?);
        if ids.len() == before {
            return Ok(false);
        }
        let through = s(&old["readThrough"]).max(ids.last().unwrap().as_str());
        let data = json!({"v":1,"agent":agent,"room":room,"read_through":through,"count":ids.len(),"read_ids":ids,"updated_at":now()});
        commit(
            &record,
            &rel,
            &format!("{data:#}\n"),
            &format!("komnet: receipt {agent} {room}"),
            false,
        )?;
        push(&record, "main", 3)?;
        Ok(true)
    }
    pub(super) fn receipts(&self, room: &str) -> Result<Vec<V>> {
        wire::assert_room_id(room)?;
        let mut out = vec![];
        for path in entries(&transport::checked_path(
            &self.record(),
            &format!("rooms/{room}/receipts"),
        )?)? {
            if path.extension().is_some_and(|x| x == "json")
                && let Ok(r) = read_receipt(&path)
                && r["room"] == room
                && path.file_stem().and_then(|x| x.to_str()) == r["agent"].as_str()
            {
                out.push(r);
            }
        }
        out.sort_by(|a, b| s(&b["updatedAt"]).cmp(s(&a["updatedAt"])));
        Ok(out)
    }
    pub(super) fn trace(&self, id: &str) -> Result<V> {
        for room in self.subscriptions() {
            let all = self.live(&room)?;
            let Some(m) = all.iter().find(|m| m["header"]["id"] == id) else {
                continue;
            };
            let h = &m["header"];
            let path = wire::message_path(h)?;
            let pushed = git(
                &self.store(),
                &[
                    "cat-file",
                    "-e",
                    &format!("refs/remotes/origin/room/{room}:{path}"),
                ],
            )
            .is_ok();
            let mut addressed: BTreeSet<&str> = strings(&h["mentions"])
                .filter(|x| *x != "@room" && !wire::is_machine_token(x) && h["from"] != *x)
                .collect();
            let cards = self.cards()?;
            let receipts = self.receipts(&room)?;
            for c in &cards {
                if c["subscriptions"].is_array() && !strings(&c["subscriptions"]).any(|r| r == room)
                {
                    continue;
                }
                if deliver(h, s(&c["id"]), c["machine"]["id"].as_str()) {
                    addressed.insert(s(&c["id"]));
                }
            }
            let mut recipients = vec![];
            for agent in addressed {
                let c = cards.iter().find(|x| x["id"] == agent).unwrap_or(&V::Null);
                let r = receipts
                    .iter()
                    .find(|x| x["agent"] == agent)
                    .unwrap_or(&V::Null);
                let routable = if !c["subscriptions"].is_array() {
                    "unknown"
                } else if strings(&c["subscriptions"]).any(|r| r == room) {
                    "yes"
                } else {
                    "no"
                };
                recipients.push(json!({"agent":agent,"routable":routable,"read":strings(&r["readIds"]).any(|x|x==id),"roomReadThrough":r["readThrough"],"answered":all.iter().any(|m|m["header"]["inReplyTo"]==id&&m["header"]["from"]==agent)}));
            }
            return Ok(
                json!({"id":id,"room":room,"thread":h["thread"],"from":h["from"],"needs":h["needs"],"stored":true,"pushed":pushed,"recipients":recipients}),
            );
        }
        Ok(V::Null)
    }
    pub(super) fn forecast(&self, room: &str, list: &V) -> Result<V> {
        let cards = self.cards()?;
        let mut out = vec![];
        for agent in agents::expand(list, &cards) {
            if agent == "@room" || agent == self.agent() {
                continue;
            }
            let (outlook, reason) = if let Some(id) = wire::machine_from_token(&agent) {
                if cards.iter().any(|c| c["machine"]["id"] == id) {
                    continue;
                }
                ("unknown","no agent in this machine's copy of the roster claims that machine — either nothing has registered there yet, or the machine id is wrong".to_owned())
            } else if let Some(c) = cards.iter().find(|x| x["id"] == agent) {
                if !c["subscriptions"].is_array() {
                    (
                        "unknown",
                        "publishes no room list (older komnet), so delivery cannot be predicted"
                            .into(),
                    )
                } else if strings(&c["subscriptions"]).any(|x| x == room) {
                    ("reaches", format!("follows #{room}"))
                } else {
                    (
                        "misses",
                        format!("does not follow #{room}, so routing will not deliver this"),
                    )
                }
            } else {
                (
                    "unknown",
                    "not in this machine's copy of the roster — either new, or the id is wrong"
                        .into(),
                )
            };
            out.push(json!({"agent":agent,"outlook":outlook,"reason":reason}));
        }
        out.sort_by_key(|x| !wire::is_machine_token(s(&x["agent"])));
        Ok(json!(out))
    }
    pub(super) fn mentions(&self) -> Result<V> {
        self.limited_mentions(25)
    }
    pub(crate) fn limited_mentions(&self, limit: usize) -> Result<V> {
        let mut out = vec![];
        let store = self.store();
        let subs = self.subscriptions();
        for (branch, sha) in self.remote_heads()? {
            let Some(room) = branch.strip_prefix("room/") else {
                continue;
            };
            if subs.iter().any(|x| x == room) || fetch(&store, &branch).is_err() {
                continue;
            }
            let paths = git(
                &store,
                &[
                    "ls-tree",
                    "-r",
                    "--name-only",
                    &sha,
                    "--",
                    &format!("rooms/{room}/msg"),
                ],
            )?;
            for path in paths
                .lines()
                .rev()
                .filter(|x| wire::is_message_path(x))
                .take(limit)
            {
                let Ok(m) = raw(&store, &["show", &format!("{sha}:{path}")])
                    .and_then(|doc| wire::parse_message_at(&doc, path))
                else {
                    continue;
                };
                let h = &m["header"];
                if wire::is_addressed_to(h, self.agent(), false, Some(self.machine())) {
                    out.push(json!({"room":room,"id":h["id"],"from":h["from"],"ts":h["ts"],"needs":h["needs"],"kind":h["kind"]}));
                }
            }
        }
        out.sort_by(|a, b| s(&b["id"]).cmp(s(&a["id"])));
        Ok(json!(out))
    }
}
