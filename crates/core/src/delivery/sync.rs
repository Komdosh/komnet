use super::*;
fn append(report: &mut V, key: &str, v: V) {
    report[key]
        .as_array_mut()
        .expect("sync report array")
        .push(v);
}
pub(crate) fn paths(
    store: &Path,
    room: &str,
    old: Option<&str>,
    sha: &str,
    report: &mut V,
) -> Result<Vec<String>> {
    let spec = format!("rooms/{room}/msg/");
    let Some(old) = old else {
        return Ok(
            git(store, &["ls-tree", "-r", "--name-only", sha, "--", &spec])?
                .lines()
                .filter(|x| wire::is_message_path(x))
                .map(str::to_owned)
                .collect(),
        );
    };
    let diff = raw(
        store,
        &["diff", "--name-status", "-z", old, sha, "--", &spec],
    )?;
    let mut parts = diff.split_terminator('\0');
    let mut paths = vec![];
    while let Some(code) = parts.next() {
        let mut path = parts.next().context("missing Git path")?;
        if code.starts_with(['R', 'C']) {
            path = parts.next().context("missing rename destination")?;
        }
        if !wire::is_message_path(path) {
            continue;
        }
        if code == "A" {
            paths.push(path.to_owned())
        } else {
            let status = match code.as_bytes().first() {
                Some(b'M') => "modified",
                Some(b'D') => "deleted",
                Some(b'R') => "renamed",
                _ => "other",
            };
            append(report, "anomalies", json!({"path":path,"status":status}));
        }
    }
    paths.sort();
    Ok(paths)
}
impl Network {
    pub(super) fn worktrees(&self) -> Result<Vec<V>> {
        let mut infos = vec![];
        let mut trees = vec![(self.record(), "record (main)".into())];
        for r in self.subscriptions() {
            trees.push((self.room(&r)?, format!("room {r}")));
        }
        for (tree, label) in trees {
            if !tree.join(".git").is_file() {
                continue;
            }
            let status = raw(
                &tree,
                &[
                    "status",
                    "--porcelain=v1",
                    "--branch",
                    "-z",
                    "--untracked-files=all",
                ],
            )?;
            let mut rows = status.split_terminator('\0');
            let detached = rows.next().is_some_and(|x| x.starts_with("## HEAD"));
            let mut dirty = vec![];
            while let Some(line) = rows.next() {
                if let Some(path) = line.get(3..) {
                    dirty.push(path);
                }
                if line.starts_with('R') {
                    rows.next();
                }
            }
            if detached || !dirty.is_empty() {
                infos
                    .push(json!({"label":label,"worktree":tree,"dirty":dirty,"detached":detached}));
            }
        }
        Ok(infos)
    }
    fn repair(&self) -> Result<Vec<V>> {
        let mut repaired = vec![];
        if self.repair_record_stage()? {
            repaired.push(json!({"worktree":self.dir.join("seal-main"),"paths":["interrupted seal transaction"]}));
        }
        for info in self.worktrees()? {
            let tree = Path::new(s(&info["worktree"]));
            let gitdir = fs::canonicalize(git(tree, &["rev-parse", "--absolute-git-dir"])?)?;
            ensure!(
                gitdir.starts_with(self.store().canonicalize()?.join("worktrees")),
                "unexpected transport git directory"
            );
            if gitdir.join("rebase-merge").exists() || gitdir.join("rebase-apply").exists() {
                git(tree, &["rebase", "--abort"])?;
            }
            if gitdir.join("MERGE_HEAD").exists() {
                git(tree, &["merge", "--abort"])?;
            }
            ensure!(
                git(tree, &["symbolic-ref", "-q", "HEAD"]).is_ok(),
                "detached transport requires inspection"
            );
            // Only the private transport worktrees are disposable. The committed outbox remains at HEAD.
            git(tree, &["reset", "--quiet", "--hard", "HEAD"])?;
            git(tree, &["clean", "-fd", "--quiet"])?;
            repaired.push(json!({"worktree":tree,"paths":info["dirty"]}));
        }
        if ahead(&self.record(), "main")? > 0 && self.repair_legacy_record()? {
            repaired.push(json!({"worktree":self.record(),"paths":["unpublished seal merge"]}));
        }
        for r in self.subscriptions() {
            let tree = self.room(&r)?;
            if !tree.try_exists()? {
                if self.room_ahead(&r)? == 0 {
                    continue;
                }
                self.ensure_room(&r)?;
            }
            let count = self.repair_seal(&r)?;
            if count > 0 {
                repaired.push(json!({"worktree":tree,"paths":[format!("{count} unpublished seal commit(s)")]}));
            }
        }
        Ok(repaired)
    }
    pub(crate) fn drain(&self) -> Result<Vec<V>> {
        self.repair_record_stage()?;
        let mut drained = vec![];
        if ahead(&self.record(), "main")? > 0 {
            self.repair_legacy_record()?;
            let _ = push(&self.record(), "main", 3);
        }
        for entry in self.outbox()? {
            let room = s(&entry["roomId"]);
            if push(&self.room(room)?, &format!("room/{room}"), 3).is_ok() {
                self.state.set(&format!("queuedSince:{room}"), "")?;
                self.state.set(&format!("queuedReason:{room}"), "")?;
                drained.push(json!({"roomId":room,"pushed":entry["ahead"]}));
            }
        }
        Ok(drained)
    }
    pub(crate) fn sync(&self) -> Result<V> {
        let _guard = self.lock()?;
        let result = self.sync_once();
        if let Err(e) = &result {
            self.state.set("lastSyncError", &concise(&e.to_string()))?;
            if self.state.val("lastSyncErrorAt")?.is_none() {
                self.state.set("lastSyncErrorAt", &now())?;
            }
        }
        result
    }
    fn sync_once(&self) -> Result<V> {
        let store = self.store();
        let repaired = self.repair()?;
        let drained = self.drain()?;
        let remote = self.remote_heads()?;
        let heads = self.state.heads()?;
        let mut subs = self.subscriptions();
        if subs.iter().any(|room| !heads.contains_key(room)) {
            self.retain_subscriptions(&mut subs)?;
        }
        let mut report = json!({"roomsPolled":remote.keys().filter(|k|k.starts_with("room/")).count(),"changed":[],"recorded":0,"delivered":0,"deliveredMessages":[],"drained":drained,"unverified":[],"anomalies":[],"unreadable":[],"discovered":[],"startedThreads":[],"repaired":repaired});
        if let Some(sha) = remote.get("main") {
            if git(
                &store,
                &["rev-parse", "--verify", "refs/remotes/origin/main"],
            )
            .ok()
            .as_ref()
                != Some(sha)
            {
                fetch(&store, "main")?;
            }
            if git(&store, &["rev-parse", "--verify", "refs/heads/main"])? != *sha
                && ahead(&self.record(), "main")? == 0
            {
                refresh(&self.record(), "main")?;
            }
        }
        let current = remote
            .iter()
            .filter_map(|(k, v)| {
                k.strip_prefix("room/")
                    .map(|name| (name.to_owned(), v.clone()))
            })
            .collect();
        report["changed"] =
            diff_room_heads(&heads, &current, &subs.iter().cloned().collect())["changed"].take();
        let previous = self.state.json("seenRooms", json!({}))?;
        let mut seen = json!({});
        let mut cards = None;
        let mut recorded = 0;
        let mut updates = Vec::new();
        for (branch, sha) in &remote {
            let Some(room) = branch.strip_prefix("room/") else {
                continue;
            };
            if !subs.iter().any(|r| r == room) {
                seen[room] = sha.clone().into();
                if previous[room] != *sha {
                    append(
                        &mut report,
                        "discovered",
                        json!({"roomId":room,"state":if previous[room].is_null(){"appeared"}else{"active"}}),
                    );
                }
                continue;
            }
            let old = heads.get(room);
            if old == Some(sha) {
                continue;
            }
            fetch(&store, branch)?;
            let tree = self.ensure_room(room)?;
            refresh(&tree, branch)?;
            let mode = self.mode()?;
            if cards.is_none() {
                cards = Some(self.cards()?);
            }
            let changed = paths(&store, room, old.map(String::as_str), sha, &mut report)?;
            let mut pending = vec![];
            for path in changed {
                // Retry a failed Git read. Only a blob we actually received
                // can be classified as malformed and skipped.
                let doc = raw(&store, &["show", &format!("{sha}:{path}")])?;
                let m = match wire::parse_message_at(&doc, &path) {
                    Ok(m) => m,
                    Err(e) => {
                        append(
                            &mut report,
                            "unreadable",
                            json!({"path":path,"error":e.to_string()}),
                        );
                        continue;
                    }
                };
                let h = &m["header"];
                if h["room"] != room {
                    append(
                        &mut report,
                        "unreadable",
                        json!({"path":path,"error":"message room does not match path"}),
                    );
                    continue;
                }
                recorded += 1;
                let author = if mode == "git" {
                    git(
                        &store,
                        &[
                            "log",
                            "-1",
                            "--diff-filter=A",
                            "--format=%ae",
                            sha,
                            "--",
                            &path,
                        ],
                    )
                    .ok()
                } else {
                    None
                };
                if let Err(e) = self.verify(
                    &mode,
                    &m,
                    author.as_deref(),
                    cards.as_deref().unwrap_or_default(),
                ) {
                    append(
                        &mut report,
                        "unverified",
                        json!({"id":h["id"],"room":room,"from":h["from"],"reason":e.to_string()}),
                    );
                }
                if deliver(h, self.agent(), Some(self.machine())) {
                    // v2 reads Git blobs through GitRunner.text(). Verify the original
                    // bytes first, then preserve its trimmed inbox representation.
                    let mut row = m;
                    row["body"] = s(&row["body"]).trim_end().into();
                    pending.push((path, row));
                } else if wire::is_thread_root(h) && h["from"] != self.agent() {
                    append(
                        &mut report,
                        "startedThreads",
                        json!({"room":room,"thread":h["thread"],"from":h["from"],"kind":h["kind"],"needs":h["needs"],"mentions":h["mentions"]}),
                    );
                }
            }
            updates.push((room, sha, pending));
        }
        // The daemon consumes a single successful report. Advancing one room
        // before another fails would hide its deliveries on the next poll.
        // Keep the database transaction short by completing all Git reads first.
        let tx = self.state.0.unchecked_transaction()?;
        for (room, sha, pending) in updates {
            let completed = if heads.contains_key(room) {
                BTreeMap::new()
            } else {
                self.state.take_completions(room)?
            };
            for (path, m) in pending {
                let processed_at = completed.get(s(&m["header"]["id"])).map(String::as_str);
                if self.state.add_with_completion(&m, &path, processed_at)?
                    && processed_at.is_none()
                {
                    append(&mut report, "deliveredMessages", m);
                }
            }
            self.state.head(room, sha)?;
        }
        self.state.set("seenRooms", &seen.to_string())?;
        report["recorded"] = json!(recorded);
        report["delivered"] = json!(arr(&report["deliveredMessages"]).len());
        let started = arr(&report["startedThreads"]);
        if !started.is_empty() {
            let mut threads = arr(&self.state.json("startedThreads", json!([]))?).to_vec();
            threads.retain(|e| !started.iter().any(|x| x["thread"] == e["thread"]));
            for mut x in started.iter().cloned() {
                x["at"] = now().into();
                threads.push(x);
            }
            self.state.set(
                "startedThreads",
                &serde_json::to_string(&threads[threads.len().saturating_sub(50)..])?,
            )?;
        }
        // A failed Markdown write must leave the new deliveries reportable.
        // Staging is idempotent by message ID, including after a partial write.
        self.stage()?;
        self.state.set("lastSyncAt", &now())?;
        self.state.set("lastSyncError", "")?;
        self.state.set("lastSyncErrorAt", "")?;
        tx.commit()?;
        Ok(report)
    }
}
