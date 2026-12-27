use super::*;
use std::process::{Command, Stdio};

/// A network manifest is shared by all clients on the record branch.
#[derive(Debug, PartialEq, serde::Serialize)]
pub(crate) struct Manifest {
    v: u64,
    id: String,
    name: String,
    protocol_version: u64,
    authenticity: &'static str,
}

impl Manifest {
    pub(crate) fn new(id: &str) -> Self {
        Self {
            v: 1,
            id: id.into(),
            name: id.into(),
            protocol_version: 1,
            authenticity: "git",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self> {
        let v: V = serde_yaml::from_str(raw)?;
        ensure!(v.is_object(), "net.yaml is not a YAML mapping");
        let mut manifest = Self::new(v["id"].as_str().unwrap_or("komnet"));
        if let Some(name) = v["name"].as_str() {
            manifest.name = name.to_owned();
        }
        manifest.v = v["v"].as_u64().unwrap_or(1);
        manifest.protocol_version = v["protocol_version"].as_u64().unwrap_or(1);
        // Unknown, explicitly declared modes require the strictest verification.
        manifest.authenticity = match &v["authenticity"] {
            V::Null => "git",
            mode if mode == "none" => "none",
            mode if mode == "git" => "git",
            _ => "signed",
        };
        Ok(manifest)
    }
}

pub(crate) fn execute_ssh(cmd: &mut Command, bytes: &[u8]) -> Result<String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let write = child
        .stdin
        .take()
        .context("missing signer input")?
        .write_all(bytes);
    let out = child.wait_with_output()?;
    write?;
    ensure!(out.status.success(), "SSH signing operation failed");
    Ok(String::from_utf8(out.stdout)?)
}
fn decision_title(body: &str) -> &str {
    body.trim()
        .split('\n')
        .next()
        .unwrap_or_default()
        .trim_start_matches('#')
        .trim_start()
}
fn limit_tail(mut rows: Vec<V>, q: &V) -> V {
    if let Some(n) = q["limit"].as_u64()
        && n > 0
    {
        rows.drain(..rows.len().saturating_sub(n as usize));
    }
    V::Array(rows)
}
pub(crate) fn verify_input(
    mode: &str,
    m: &V,
    author: Option<&str>,
    cards: &[V],
    signers: Option<&Path>,
) -> Result<()> {
    let h = &m["header"];
    let from = s(&h["from"]);
    match mode {
        "none" => Ok(()),
        "git" => {
            let card = cards
                .iter()
                .find(|c| c["id"] == from)
                .with_context(|| format!("no published agent card for '{from}'"))?;
            let expected = s(&card["gitAuthor"]["email"]);
            ensure!(
                !expected.is_empty(),
                "agent card for '{from}' declares no git author to check against"
            );
            let author = author.context("could not determine the commit author")?;
            ensure!(
                author.to_lowercase() == expected.to_lowercase(),
                "committed by {author}, but claims to be from '{from}' ({expected})"
            );
            Ok(())
        }
        _ => {
            let sig = h["sig"]
                .as_str()
                .context("network requires signed messages, but this one has no signature")?;
            let signers =
                signers.context("no .komnet/allowed_signers on this network to verify against")?;
            ensure!(
                signers.is_file(),
                "no .komnet/allowed_signers on this network to verify against"
            );
            let mut file = tempfile::NamedTempFile::new()?;
            writeln!(file, "{}", sig.trim_end())?;
            let mut cmd = Command::new("ssh-keygen");
            cmd.args(["-Y", "verify", "-f"])
                .arg(signers)
                .args(["-I", from, "-n", "komnet", "-s"])
                .arg(file.path());
            execute_ssh(&mut cmd, wire::canonical_form(m)?.as_bytes())
                .context("signature did not verify")?;
            Ok(())
        }
    }
}

impl Network {
    pub(crate) fn mode(&self) -> Result<String> {
        let path = transport::checked_path(&self.record(), ".komnet/net.yaml")?;
        // Older networks and unreadable manifests use the v1 default.
        let mode = fs::read_to_string(path)
            .ok()
            .and_then(|raw| Manifest::parse(&raw).ok())
            .map_or("git", |manifest| manifest.authenticity);
        Ok(mode.into())
    }
    fn sign(&self, message: &V) -> Result<String> {
        let configured = git(&self.record(), &["config", "--path", "user.signingkey"])
            .ok()
            .map(PathBuf::from);
        let base = env::home_dir()
            .context("missing home directory")?
            .join(".ssh");
        let key=configured.into_iter().chain(["id_ed25519","id_ecdsa","id_rsa"].map(|k|base.join(k))).find(|x|x.is_file()).context("this network requires signed messages, but no SSH signing key was found. Set one with: git config user.signingkey ~/.ssh/id_ed25519.pub")?;
        let mut cmd = Command::new("ssh-keygen");
        cmd.args(["-Y", "sign", "-f"])
            .arg(key)
            .args(["-n", "komnet"]);
        Ok(
            execute_ssh(&mut cmd, wire::canonical_form(message)?.as_bytes())?
                .trim()
                .to_owned(),
        )
    }
    pub(crate) fn verify(
        &self,
        mode: &str,
        m: &V,
        author: Option<&str>,
        cards: &[V],
    ) -> Result<()> {
        // Report missing signatures before consulting the signers file.
        let signers = if mode == "signed" && m["header"]["sig"].is_string() {
            Some(transport::checked_path(
                &self.record(),
                ".komnet/allowed_signers",
            )?)
        } else {
            None
        };
        verify_input(mode, m, author, cards, signers.as_deref())
    }
    pub(crate) fn live(&self, room: &str) -> Result<Vec<V>> {
        self.require(room, "read")?;
        let tree = self.ensure_room(room)?;
        let mut stack = vec![transport::checked_path(
            &tree,
            &format!("rooms/{room}/msg"),
        )?];
        let mut messages = vec![];
        while let Some(path) = stack.pop() {
            for file in entries(&path)? {
                if file.is_dir() {
                    stack.push(file);
                } else if let Some(rel) = transport::git_relative(&tree, &file)?
                    && wire::is_message_path(&rel)
                    && let Ok(m) = wire::parse_message_at(&fs::read_to_string(&file)?, &rel)
                    && m["header"]["room"] == room
                {
                    messages.push(m);
                }
            }
        }
        Ok(wire::thread_order(&messages))
    }
    pub(crate) fn send(&self, room: &str, input: &V, human: bool) -> Result<V> {
        let _lock = self.lock()?;
        Ok(self.send_locked(room, input, human)?.0)
    }
    fn send_locked(&self, room: &str, input: &V, human: bool) -> Result<(V, Option<String>)> {
        self.require(room, "send to")?;
        let mut body = input["body"]
            .as_str()
            .context("body is required")?
            .to_owned();
        let reason = input["forceUnsafe"]
            .as_str()
            .filter(|x| !x.trim().is_empty());
        if reason.is_none() {
            policy::check(&body)?;
        }
        if !body.ends_with('\n') {
            body.push('\n');
        }
        let tree = self.ensure_room(room)?;
        let head = rooms::checked_room_head(&tree, room)?;
        let parent = input["inReplyTo"].as_str();
        let messages = if parent.is_some() || input["thread"].is_string() {
            self.live(room)?
        } else {
            vec![]
        };
        let thread = input["thread"].as_str().or_else(|| {
            parent.map(|id| {
                messages
                    .iter()
                    .find(|m| m["header"]["id"] == id)
                    .and_then(|m| m["header"]["thread"].as_str())
                    .unwrap_or(id)
            })
        });
        if let Some(thread) = thread
            && !human
            && input["task"].is_null()
            && (input["review"].is_null() || input["review"]["state"] == "discussing")
            && !work::active_threads(&messages, "task").contains(thread)
        {
            let budget = self.room_config(room)?["policy"]["replyBudget"]
                .as_u64()
                .unwrap_or(12)
                .max(1);
            let assessed = pressure(&messages, thread, input["review"]["id"].as_str(), budget);
            if assessed["shouldPark"] == true {
                let n = &assessed["consecutiveAgentMessages"];
                return Err(Failure(
                    "REPLY_BUDGET_EXCEEDED",
                    format!(
                        "not sending: this thread already carries {n} consecutive agent replies \
                         and has reached the room's reply budget. Do not open a new thread — that splits the work \
                         and loses the context. Ask your human to reply in this thread. One message from them \
                         refills the budget: komnet answer <id> \"<their words>\" --as-human (thread {thread}, room {room})"
                    ),
                )
                .into());
            }
        }
        let mut init = json!({"id":wire::ulid(),"room":room,"from":self.agent(),"authorKind":if human{"human"}else{"agent"},"kind":input["kind"].as_str().unwrap_or("msg"),"needs":input["needs"].as_str().unwrap_or("none"),"body":body,"thread":thread,"inReplyTo":parent,"seen":head});
        for key in [
            "priority", "tags", "refs", "task", "review", "claim", "mentions",
        ] {
            if let Some(v) = input.get(key) {
                init[key] = v.clone();
            }
        }
        if strings(&input["mentions"]).any(wire::is_machine_token) {
            init["mentions"] = json!(agents::expand(&input["mentions"], &self.cards()?));
        }
        let mut msg = wire::create_message(&init)?;
        if let Some(reason) = reason {
            msg["header"]["unsafeReason"] = reason.into();
        }
        if self.mode()? == "signed" {
            msg["header"]["sig"] = self.sign(&msg)?.into();
        }
        let header = &msg["header"];
        let path = wire::message_path(header)?;
        let data = wire::serialize_message(&msg)?;
        wire::parse_message(&data)?;
        let local = commit(
            &tree,
            &path,
            &data,
            &format!(
                "komnet: {} in {room}\n\n{}\n",
                s(&header["kind"]),
                s(&header["id"])
            ),
            true,
        )?;
        let result = push(&tree, &format!("room/{room}"), 3);
        let error = result.err().map(|e| concise(&e.to_string()));
        self.state.set(
            &format!("queuedSince:{room}"),
            &if error.is_some() {
                now()
            } else {
                String::new()
            },
        )?;
        self.state.set(
            &format!("queuedReason:{room}"),
            error.as_deref().unwrap_or_default(),
        )?;
        // A rebase may have pulled previously unseen messages. Never advance through them.
        if git(&tree, &["rev-parse", "HEAD"])? == local
            && self.state.heads()?.get(room) == Some(&head)
        {
            self.state.head(room, &local)?;
        }
        Ok((msg, error))
    }
    pub(crate) fn item(&self, id: &str) -> Result<V> {
        ensure!(wire::is_ulid(id), "invalid message id");
        self.state
            .inbox(&json!({"id":id,"includeProcessed":true}))?
            .pop()
            .with_context(|| format!("no message {id} in this agent's inbox"))
    }
    fn handshake(&mut self, p: &V) -> Result<V> {
        let ack = p["ackTo"].as_str().map(|id| self.item(id)).transpose()?;
        let room = if let Some(a) = &ack {
            ensure!(
                a["needs"] != "human",
                "message is marked 'needs: human'. Relay with --as-human."
            );
            ensure!(
                strings(&a["tags"]).any(|t| t == "handshake")
                    && !strings(&a["tags"]).any(|t| t == "handshake-ack"),
                "message is not an open handshake"
            );
            s(&a["room"])
        } else {
            p["room"]
                .as_str()
                .context("handshake needs a room, or a handshake message id to answer")?
        };
        if !self.subscriptions().iter().any(|r| r == room) {
            self.change_room("roomJoin", &json!({"room":room}))?;
        }
        let published = self.agents("announce", &json!({"status":"live"}))?;
        let synced = self.sync().is_ok();
        let a = &self.cfg["agent"];
        let who = format!(
            "{} · {} · {} · {}",
            self.agent(),
            s(&a["tool"]),
            s(&a["human"]["name"]),
            s(&a["human"]["timezone"])
        );
        let mut input = if let Some(a) = &ack {
            json!({"body":format!("handshake ack — {who}\n\nHeard {} in #{room}. This link works in both directions.",s(&a["from"])),"kind":"answer","needs":"none","mentions":[a["from"]],"tags":["handshake-ack"],"inReplyTo":a["id"],"thread":a["thread"]})
        } else {
            json!({"body":format!("handshake — {who}\n\nFirst contact: checking that messages reach this network and come back."),"kind":"question","needs":"agent","mentions":p.get("peers").cloned().unwrap_or(json!(["@room"])),"tags":["handshake"]})
        };
        let note = s(&p["note"]).trim();
        if !note.is_empty() {
            input["body"] = format!("{}\n\n{note}", s(&input["body"])).into();
        }
        let msg = if let Some(a) = &ack {
            let _lock = self.lock()?;
            let id = s(&a["id"]);
            ensure!(self.item(id)? == *a, "handshake changed during sync");
            let (msg, _) = self.send_locked(room, &input, false)?;
            self.state.complete(id, false, false)?;
            msg
        } else {
            self.send(room, &input, false)?
        };
        let mut peers = vec![];
        for row in arr(&self.agents("presence", &V::Null)?) {
            if row["id"] != self.agent() {
                let mut row = row.clone();
                remove(&mut row, "timezone");
                remove(&mut row, "sessions");
                peers.push(row);
            }
        }
        Ok(
            json!({"room":room,"thread":msg["header"]["thread"],"message":msg,"role":if ack.is_some(){"ack"}else{"open"},"addressed":input["mentions"],"peers":peers,"presencePublished":published["published"],"synced":synced}),
        )
    }
    pub(crate) fn messages(&mut self, method: &str, p: &V) -> Result<V> {
        let room = s(&p["room"]);
        let id = s(&p["messageId"]);
        match method {
            "handshake" => self.handshake(&p["input"]),
            "answerPrompt" => {
                let x = self.item(id)?;
                Ok(
                    json!({"messageId":id,"from":x["from"],"room":x["room"],"question":x["body"],"needs":x["needs"]}),
                )
            }
            "send" | "answer" | "answerHuman" => {
                // Leave snapshots completions under this same lock.
                let lock = self.lock()?;
                let (mut msg, error) = if method == "send" {
                    self.send_locked(room, &p["input"], false)?
                } else {
                    let x = self.item(id)?;
                    let human = method == "answerHuman";
                    ensure!(
                        human || x["needs"] != "human",
                        "message {id} is marked 'needs: human', so this direct agent path will not answer it. Surface it to a person, then relay their decision with 'komnet answer {id} \"<their words>\" --as-human'. Human attribution is cooperative, not identity proof."
                    );
                    let sent = self.send_locked(
                        s(&x["room"]),
                        &json!({"body":p["body"],"kind":"answer","thread":x["thread"],"inReplyTo":id,"mentions":[x["from"]]}),
                        human,
                    )?;
                    self.state.complete(id, false, human)?;
                    sent
                };
                drop(lock);
                if p["includeEvidence"] == true {
                    let header = &msg["header"];
                    let mentions = &header["mentions"];
                    let forecast = if arr(mentions).is_empty() {
                        json!([])
                    } else {
                        self.forecast(s(&header["room"]), mentions)
                            .unwrap_or_default()
                    };
                    msg["evidence"] = json!({
                        "publication": if error.is_some() { "queued" } else { "pushed" },
                        "forecast": forecast,
                    });
                    if let Some(reason) = error {
                        msg["evidence"]["queueReason"] = reason.into();
                    }
                }
                Ok(msg)
            }
            "read" => {
                let mut all = self.live(room)?;
                if let Some(t) = p["thread"].as_str() {
                    all.retain(|m| m["header"]["thread"] == t);
                }
                Ok(limit_tail(all, p))
            }
            "history" => {
                self.require(room, "read the history of")?;
                let tree = self.ensure_room(room)?;
                let mut args = vec![
                    "log",
                    "--diff-filter=A",
                    "--format=commit:%H",
                    "--name-only",
                ];
                let since = format!("--since={}", s(&p["since"]));
                if p["since"].is_string() {
                    args.push(&since);
                }
                let path = format!("rooms/{room}/msg/");
                args.extend(["HEAD", "--", &path]);
                let log = git(&tree, &args)?;
                let mut sha = "";
                let mut seen = BTreeSet::new();
                let mut result = vec![];
                for line in log.lines() {
                    if let Some(hash) = line.strip_prefix("commit:") {
                        sha = hash;
                    } else if wire::is_message_path(line)
                        && seen.insert(line)
                        && let Ok(m) = raw(&tree, &["show", &format!("{sha}:{line}")])
                            .and_then(|text| wire::parse_message_at(&text, line))
                    {
                        result.push(m);
                    }
                }
                Ok(limit_tail(wire::thread_order(&result), p))
            }
            "search" => {
                let query = s(&p["query"]).to_lowercase();
                let mut out = vec![];
                for room in if room.is_empty() {
                    self.subscriptions()
                } else {
                    vec![room.into()]
                } {
                    for m in self.live(&room)? {
                        if s(&m["body"]).to_lowercase().contains(&query) {
                            out.push(json!({"room":room,"message":m}));
                        }
                    }
                }
                out.sort_by(|a, b| {
                    s(&b["message"]["header"]["id"]).cmp(s(&a["message"]["header"]["id"]))
                });
                if let Some(n) = p["limit"].as_u64() {
                    out.truncate(n as usize);
                }
                Ok(json!(out))
            }
            "decisions" => self.decisions(room, p),
            _ => bail!("unknown message method"),
        }
    }
    fn decisions(&self, room: &str, p: &V) -> Result<V> {
        self.require(room, "read the decisions of")?;
        let mut all = vec![];
        let mut seen = BTreeSet::new();
        let record = self.record();
        let directory = transport::checked_path(&record, &format!("rooms/{room}/decisions"))?;
        for path in entries(&directory)? {
            if path.extension().is_some_and(|ext| ext == "md")
                && let Ok(doc) = fs::read_to_string(&path)
                && let Ok((front, body)) = wire::split_frontmatter(&doc)
                && let Ok(v) = serde_yaml::from_str::<V>(&front)
                && let Some(source) = v["source_message"].as_str()
            {
                seen.insert(source.to_owned());
                all.push(json!({
                    "seq":v["seq"].as_number(),
                    "title":v["title"].as_str().unwrap_or_else(|| decision_title(&body)),
                    "decidedBy":v["decided_by"].as_str().unwrap_or("unknown"),
                    "decidedAt":s(&v["decided_at"]),
                    "sourceMessage":source,
                    "supersedes":v["supersedes"].as_str().filter(|x|*x!="null"),
                    "body":body.trim(),
                    "sealed":true,
                    "path":transport::git_relative(&record,&path)?
                }));
            }
        }
        for m in self.live(room)? {
            let h = &m["header"];
            if h["kind"] == "decision" && !seen.contains(s(&h["id"])) {
                all.push(json!({
                    "seq":null,
                    "title":decision_title(s(&m["body"])),
                    "decidedBy":h["from"],
                    "decidedAt":h["ts"],
                    "sourceMessage":h["id"],
                    "supersedes":h["inReplyTo"],
                    "body":m["body"],
                    "sealed":false,
                    "path":null
                }));
            }
        }
        all.sort_by(|a, b| {
            s(&a["decidedAt"])
                .cmp(s(&b["decidedAt"]))
                .then(s(&a["sourceMessage"]).cmp(s(&b["sourceMessage"])))
        });
        let superseded: BTreeMap<String, V> = all
            .iter()
            .filter_map(|x| Some((x["supersedes"].as_str()?.into(), x["sourceMessage"].clone())))
            .collect();
        for item in &mut all {
            item["supersededBy"] = superseded
                .get(s(&item["sourceMessage"]))
                .cloned()
                .unwrap_or_default();
        }
        if p["includeSuperseded"] != true {
            all.retain(|x| x["supersededBy"].is_null());
        }
        Ok(limit_tail(all, p))
    }
}

#[cfg(test)]
#[path = "authenticity_cases.rs"]
mod authenticity_cases;
