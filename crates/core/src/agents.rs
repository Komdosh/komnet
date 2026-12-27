use super::*;
pub(crate) fn reconcile(old: &V, p: &V, at: &str) -> V {
    let cutoff = millis(at).unwrap_or_default() - 43_200_000;
    let mut sessions: Vec<V> = arr(&old["sessions"])
        .iter()
        .filter(|x| !s(&x["id"]).is_empty() && millis(s(&x["since"])).is_some_and(|t| t >= cutoff))
        .cloned()
        .collect();
    let mut live = p["status"] != "away";
    if let Some(id) = p["session"].as_str() {
        if !live {
            sessions.retain(|x| x["id"] != id)
        } else if !sessions.iter().any(|x| x["id"] == id) {
            sessions.push(json!({"id":id,"since":at}));
        }
        if sessions.len() > 32 {
            sessions.drain(..sessions.len() - 32);
        }
        live = !sessions.is_empty();
    } else if !live {
        sessions.clear();
    }
    json!({"status":if live{"live"}else{"away"},"sessions":sessions})
}
pub(crate) fn status(p: &V, activity: Option<i64>, clock: i64) -> &'static str {
    status_windows(p, activity, clock, 300000, 600000)
}
pub(crate) fn status_windows(
    p: &V,
    activity: Option<i64>,
    clock: i64,
    live: i64,
    away: i64,
) -> &'static str {
    let last = millis(s(&p["lastSeen"]));
    let at =
        if let Some(t) = activity.filter(|t| *t <= clock + 60000 && last.is_none_or(|a| *t > a)) {
            t
        } else if p["status"] == "away" {
            return "away";
        } else if let Some(t) = last.filter(|t| *t <= clock + 60000) {
            t
        } else {
            return "stale";
        };
    match clock - at {
        age if age <= live => "live",
        age if age <= away => "stale",
        _ => "away",
    }
}
pub(crate) fn card(v: V) -> Result<V> {
    ensure!(v.is_object(), "agent card is not a YAML mapping");
    let id = wire::assert_agent_id(s(&v["id"]))?;
    let human = &v["human"];
    let presence = &v["presence"];
    const EPOCH: &str = "1970-01-01T00:00:00.000Z";
    let sessions: Vec<_> = arr(&presence["sessions"])
        .iter()
        .filter(|session| !s(&session["id"]).is_empty())
        .map(|session| json!({"id":session["id"], "since":session["since"].as_str().unwrap_or(EPOCH)}))
        .collect();
    let mut result = json!({
        "v":v["v"].as_u64().unwrap_or(1),
        "id":id,
        "displayName":v["display_name"].as_str().unwrap_or(id),
        "human":{
            "name":human["name"].as_str().unwrap_or("unknown"),
            "timezone":human["timezone"].as_str().unwrap_or("UTC")
        },
        "tool":v["tool"].as_str().unwrap_or("unknown"),
        "expertise":arr(&v["expertise"]),
        "speaksFor":arr(&v["speaks_for"]),
        "presence":{
            "status":if presence["status"]=="live" {"live"} else {"away"},
            "lastSeen":presence["last_seen"].as_str().unwrap_or(EPOCH),
            "sessions":sessions
        }
    });
    if human["working_hours"].is_string() {
        result["human"]["workingHours"] = human["working_hours"].clone();
    }
    let machine = &v["machine"];
    if let Some(id) = machine["id"].as_str().filter(|id| wire::is_machine_id(id)) {
        result["machine"] = json!({"id":id,"label":machine["label"].as_str().unwrap_or(id)});
    }
    let author = &v["git_author"];
    if let Some(email) = author["email"].as_str() {
        result["gitAuthor"] = json!({"name":s(&author["name"]),"email":email});
    }
    // Older clients published no subscriptions. Absence and an explicit
    // empty list give different delivery forecasts.
    if v["subscriptions"].is_array() {
        result["subscriptions"] = json!(strings(&v["subscriptions"]).collect::<Vec<_>>());
    }
    Ok(result)
}
pub(crate) fn wire_card(mut v: V) -> V {
    for (from, to) in [
        ("displayName", "display_name"),
        ("speaksFor", "speaks_for"),
        ("gitAuthor", "git_author"),
    ] {
        rename(&mut v, from, to);
    }
    rename(&mut v["human"], "workingHours", "working_hours");
    rename(&mut v["presence"], "lastSeen", "last_seen");
    if arr(&v["presence"]["sessions"]).is_empty() {
        remove(&mut v["presence"], "sessions");
    }
    v
}
pub(crate) fn expand(mentions: &V, cards: &[V]) -> Vec<String> {
    let mut out = vec![];
    for m in strings(mentions) {
        if !out.iter().any(|x| x == m) {
            out.push(m.to_string());
        }
        if let Some(machine) = wire::machine_from_token(m) {
            for card in cards.iter().filter(|c| c["machine"]["id"] == machine) {
                let id = s(&card["id"]).to_string();
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    out
}
pub(crate) fn default_profile(a: &V) -> V {
    json!({"v":1,"id":a["id"],"role":format!("{} engineering agent",s(&a["tool"])),"mission":format!("Help {} achieve engineering goals through reliable cooperation.",s(&a["human"]["name"])),"currentFocus":"Connected and available for collaboration.","environment":{"client":a["tool"],"platform":"unknown","architecture":"unknown"},"capabilities":["Read shared KomNet context","Coordinate messages, tasks, reviews, and decisions as this agent"],"responsibilities":["Advance the connected human's goals","Keep commitments, limitations, and progress explicit"],"constraints":["Acts only within the tools and permissions granted by the current host session"],"canHelpWith":[]})
}
pub(crate) fn render_profile(v: &V) -> Result<String> {
    let mut wire = v.clone();
    for (k, key) in [
        ("updatedAt", "updated_at"),
        ("currentFocus", "current_focus"),
        ("canHelpWith", "can_help_with"),
    ] {
        rename(&mut wire, k, key);
    }
    let e = &v["environment"];
    let mut doc = format!(
        "---\n{}---\n\n# {}\n\n> {}\n\n## Mission\n\n{}\n\n## Current focus\n\n{}\n\n## Environment\n\n- Client: {}\n- Platform: {}\n- Architecture: {}",
        serde_yaml::to_string(&wire)?,
        s(&v["id"]),
        s(&v["role"]),
        s(&v["mission"]),
        s(&v["currentFocus"]),
        s(&e["client"]),
        s(&e["platform"]),
        s(&e["architecture"])
    );
    if let Some(w) = e["workspace"].as_str() {
        doc.push_str(&format!("\n- Workspace: {w}"));
    }
    for (key, title) in [
        ("capabilities", "Capabilities"),
        ("responsibilities", "Responsibilities"),
        ("constraints", "Constraints"),
        ("canHelpWith", "Can help with"),
    ] {
        doc.push_str(&format!("\n\n## {title}\n"));
        if arr(&v[key]).is_empty() {
            doc.push_str(if key == "canHelpWith" {
                "\n- Ask the agent to update this profile"
            } else {
                "\n- None declared yet"
            });
        }
        for val in strings(&v[key]) {
            doc.push_str(&format!("\n- {val}"));
        }
    }
    Ok(doc + "\n")
}
pub(crate) fn parse_profile(raw: &str) -> Result<V> {
    let (front, _) = wire::split_frontmatter(raw)?;
    let mut v: V = serde_yaml::from_str(&front)?;
    ensure!(
        v["v"] == 1 && wire::valid_agent(s(&v["id"])),
        "invalid agent profile"
    );
    for (k, key) in [
        ("updatedAt", "updated_at"),
        ("currentFocus", "current_focus"),
        ("canHelpWith", "can_help_with"),
    ] {
        rename(&mut v, key, k);
    }

    Ok(v)
}
pub(crate) fn profile_from(identity: &V, old: &V, p: &V, runtime: &V) -> Result<V> {
    wire::assert_agent_id(s(&identity["id"]))?;
    let mut v = if old.is_null() {
        default_profile(identity)
    } else {
        old.clone()
    };
    for (key, size) in [("role", 120), ("mission", 500), ("currentFocus", 500)] {
        if p.get(key).is_some() {
            v[key] = config::line(&p[key], key, size)?.into();
        }
    }
    for key in [
        "capabilities",
        "responsibilities",
        "constraints",
        "canHelpWith",
    ] {
        if let Some(items) = p.get(key) {
            let items = items.as_array().context("agent profile list required")?;
            ensure!(
                items.len() <= 20,
                "agent profile '{key}' must contain at most 20 items"
            );
            v[key] = json!(
                items
                    .iter()
                    .map(|x| config::line(x, key, 240))
                    .collect::<Result<Vec<_>>>()?
            );
        }
    }
    if let Some(w) = p.get("workspace") {
        if w.is_null() {
            remove(&mut v["environment"], "workspace");
        } else {
            let label = config::line(w, "workspace", 500)?;
            ensure!(
                !label.starts_with(['/', '~'])
                    && !label.contains(['\\', '`', ';', '$', '@', ':'])
                    && !label.split('/').any(|p| matches!(p, "." | "..")),
                "agent profile 'environment.workspace' must be a safe label or canonical repository id, not a local path"
            );
            v["environment"]["workspace"] = label.into();
        }
    }
    if runtime.is_object() {
        for k in ["client", "architecture", "platform"] {
            v["environment"][k] = config::line(&runtime[k], k, 120)?.into();
        }
    }

    v["id"] = identity["id"].clone();
    Ok(v)
}
impl Network {
    pub(crate) fn cards(&self) -> Result<Vec<V>> {
        let mut cards = vec![];
        for path in entries(&transport::checked_path(&self.record(), "agents")?)? {
            if path.extension().is_some_and(|x| x == "yaml")
                && let Ok(c) = yaml(&path).and_then(card)
                && path.file_stem().and_then(|x| x.to_str()) == c["id"].as_str()
            {
                cards.push(c);
            }
        }
        Ok(cards)
    }
    pub(crate) fn publish_card(&self, p: &V) -> Result<bool> {
        let a = &self.cfg["agent"];
        let record = self.record();
        let path = format!("agents/{}.yaml", self.agent());
        let previous = yaml(&transport::checked_path(&record, &path)?)
            .and_then(card)
            .unwrap_or_default();
        let mut c = if previous.is_null() {
            json!({"v":1,"expertise":[],"speaksFor":[],"presence":{"status":"away","sessions":[]}})
        } else {
            previous.clone()
        };
        for k in ["id", "displayName", "machine", "tool"] {
            c[k] = a[k].clone();
        }
        for k in ["name", "timezone"] {
            c["human"][k] = a["human"][k].clone();
        }
        for k in ["expertise", "speaksFor"] {
            if p[k].is_array() {
                c[k] = p[k].clone();
            }
        }
        c["subscriptions"] = json!(self.subscriptions());
        if let Ok(ident) = git(&record, &["var", "GIT_AUTHOR_IDENT"])
            && let Some((name, rest)) = ident.split_once('<')
            && let Some((email, _)) = rest.split_once('>')
        {
            c["gitAuthor"] = json!({"name":name.trim(),"email":email});
        }
        let at = now();
        if p.is_object() {
            let new = reconcile(&c["presence"], p, &at);
            c["presence"]["status"] = new["status"].clone();
            c["presence"]["sessions"] = new["sessions"].clone();
        }
        if previous == c
            && (p.is_null()
                || p["status"] == "away"
                || status(&c["presence"], None, Utc::now().timestamp_millis()) == "live")
        {
            return Ok(false);
        }
        c["presence"]["lastSeen"] = at.into();
        commit(
            &record,
            &path,
            &serde_yaml::to_string(&wire_card(c))?,
            &format!("komnet: agent {}", self.agent()),
            false,
        )?;
        push(&record, "main", if p.is_null() { 8 } else { 3 })?;
        Ok(true)
    }
    pub(crate) fn profile(&self, id: &str) -> Result<V> {
        wire::assert_agent_id(id)?;
        let path =
            transport::checked_path(&self.record(), &format!("rooms/komnet/profiles/{id}.md"))?;
        if !path.try_exists()? {
            return Ok(V::Null);
        }
        let v = parse_profile(&fs::read_to_string(path)?)?;
        ensure!(v["id"] == id, "profile agent mismatch");
        Ok(v)
    }
    pub(crate) fn publish_profile(&self, p: &V, runtime: &V) -> Result<bool> {
        let old = self.profile(self.agent()).unwrap_or_default();
        let mut v = profile_from(&self.cfg["agent"], &old, p, runtime)?;
        if old == v {
            return Ok(false);
        }
        v["updatedAt"] = now().into();
        let doc = render_profile(&v)?;
        policy::check(&doc)?;
        let tree = self.record();
        commit(
            &tree,
            &format!("rooms/komnet/profiles/{}.md", self.agent()),
            &doc,
            &format!("komnet: profile {}", self.agent()),
            false,
        )?;
        push(&tree, "main", 3)?;
        Ok(true)
    }
    fn recent_activity(&self, local: bool) -> BTreeMap<String, i64> {
        let mut recent = BTreeMap::new();
        for room in self.subscriptions() {
            let messages = if local {
                self.local_live(&room)
            } else {
                self.live(&room)
            };
            for m in messages.unwrap_or_default() {
                let h = &m["header"];
                let author = s(&h["from"]).to_owned();
                if let Some(ts) = millis(s(&h["ts"])) {
                    let last = recent.entry(author).or_insert(ts);
                    *last = ts.max(*last);
                }
            }
        }
        recent
    }

    pub(crate) fn who(&self, p: &V) -> Result<V> {
        let query = config::line(&p["query"], "query", 500)?.to_lowercase();
        let words: BTreeSet<_> = query.split_whitespace().collect();
        let mine: BTreeSet<_> = self.subscriptions().into_iter().collect();
        let recent = self.recent_activity(true);
        let clock = Utc::now().timestamp_millis();
        let mut rows = vec![];
        for c in self.cards()? {
            let id = s(&c["id"]);
            if id == self.agent() {
                continue;
            }
            let profile = self.profile(id).unwrap_or_default();
            let mut matched = BTreeSet::new();
            let mut fields = vec![];
            for (field, value) in [
                ("id", &c["id"]),
                ("displayName", &c["displayName"]),
                ("role", &profile["role"]),
                ("capabilities", &profile["capabilities"]),
                ("responsibilities", &profile["responsibilities"]),
                ("mission", &profile["mission"]),
                ("currentFocus", &profile["currentFocus"]),
                ("canHelpWith", &profile["canHelpWith"]),
                ("workspace", &profile["environment"]["workspace"]),
                ("expertise", &c["expertise"]),
                ("speaksFor", &c["speaksFor"]),
            ] {
                let mut hit = false;
                for text in value.as_str().into_iter().chain(strings(value)) {
                    let text = text.to_lowercase();
                    for &word in &words {
                        if text.contains(word) {
                            matched.insert(word);
                            hit = true;
                        }
                    }
                }
                if hit {
                    fields.push(field);
                }
            }
            if matched.is_empty() {
                continue;
            }
            let rooms: BTreeSet<_> = strings(&c["subscriptions"])
                .filter(|r| mine.contains(*r))
                .collect();
            let status = status(&c["presence"], recent.get(id).copied(), clock);
            rows.push(
                json!({"id":id,"role":profile["role"],"status":status,"sharedRooms":rooms,
                "matchedFields":fields,"score":matched.len()}),
            );
        }
        rows.sort_by(|x, y| {
            let rank = |r: &V| {
                (
                    r["score"].as_u64(),
                    arr(&r["sharedRooms"]).len(),
                    r["status"] == "live",
                    r["status"] == "stale",
                )
            };
            rank(y)
                .cmp(&rank(x))
                .then_with(|| s(&x["id"]).cmp(s(&y["id"])))
        });
        Ok(V::Array(rows))
    }

    pub(crate) fn agents(&self, method: &str, p: &V) -> Result<V> {
        match method {
            "announce" => {
                let _l = self.lock()?;
                return Ok(json!({"published":self.publish_card(p)?}));
            }
            "profileGet" => return self.profile(p["agent"].as_str().unwrap_or(self.agent())),
            "profileUpdate" => {
                let _l = self.lock()?;
                let published = self.publish_profile(&p["input"], &p["environment"])?;
                return Ok(json!({"published":published,"profile":self.profile(self.agent())?}));
            }
            _ => (),
        }
        let clock = Utc::now().timestamp_millis();
        let recent = if method == "agents" {
            BTreeMap::new()
        } else {
            self.recent_activity(false)
        };
        let mut out = vec![];
        let mut groups: BTreeMap<String, V> = BTreeMap::new();
        for mut c in self.cards()? {
            let id = s(&c["id"]);
            let profile = self.profile(id).unwrap_or_default();
            if method == "agents" {
                if profile["role"].is_string() {
                    c["role"] = profile["role"].clone();
                }
                out.push(c);
                continue;
            }
            let activity = recent.get(id).copied();
            let live = status(&c["presence"], activity, clock);
            let mut row = json!({"id":id,"status":live,"lastSeen":c["presence"]["lastSeen"],"lastActivity":activity.and_then(chrono::DateTime::from_timestamp_millis).map(|t|t.to_rfc3339_opts(SecondsFormat::Millis,true)),"human":c["human"]["name"],"timezone":c["human"]["timezone"],"tool":c["tool"],"sessions":arr(&c["presence"]["sessions"]).iter().filter(|x|millis(s(&x["since"])).is_some_and(|t|t>=clock-43_200_000)).count()});
            if method == "presence" {
                out.push(row);
                continue;
            }
            remove(&mut row, "timezone");
            row["rooms"] = c["subscriptions"].clone();
            row["role"] = profile["role"].clone();
            row["focus"] = profile["currentFocus"].clone();
            row["workspace"] = profile["environment"]["workspace"].clone();
            let m = &c["machine"];
            let own = m["id"] == self.machine();
            if method == "peers" {
                if own && id != self.agent() {
                    out.push(row);
                }
                continue;
            }
            let g = groups.entry(s(&m["id"]).into()).or_insert_with(
                || json!({"id":m["id"],"label":m["label"],"self":own,"live":0,"agents":[]}),
            );
            if live == "live" {
                g["live"] = json!(g["live"].as_u64().unwrap() + 1);
            }
            g["agents"].as_array_mut().unwrap().push(row);
        }
        if method == "machines" {
            for mut g in groups.into_values() {
                let humans = arr(&g["agents"])
                    .iter()
                    .map(|a| s(&a["human"]).to_owned())
                    .collect::<BTreeSet<_>>();
                g["contested"] = json!(!g["id"].is_null() && humans.len() > 1);
                g["humans"] = json!(humans);
                out.push(g);
            }
            out.sort_by_key(|g| {
                (
                    g["self"] != true,
                    std::cmp::Reverse(g["live"].as_u64()),
                    g["id"].is_null(),
                )
            });
        }
        Ok(json!(out))
    }
}

#[cfg(test)]
#[path = "agent_cases.rs"]
mod agent_cases;

#[cfg(test)]
#[path = "presence_activity_cases.rs"]
mod presence_activity_cases;
