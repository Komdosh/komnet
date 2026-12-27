use super::*;

// Push and outbox accounting use the named branch, even when HEAD points elsewhere.
pub(crate) fn checked_room_head(tree: &Path, room: &str) -> Result<String> {
    let output = git(tree, &["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"])?;
    let mut lines = output.lines();
    let head = lines.next().unwrap_or_default();
    let branch = format!("room/{room}");
    ensure!(
        matches!(head.len(), 40 | 64)
            && head.bytes().all(|c| c.is_ascii_hexdigit())
            && lines.next() == Some(format!("refs/heads/{branch}").as_str())
            && lines.next().is_none(),
        "room {room} has a detached or unexpected HEAD. Inspect the worktree with 'komnet doctor' and restore {branch}."
    );
    Ok(head.to_owned())
}

impl Network {
    pub(crate) fn scope(&self) -> Result<()> {
        let store = self.store();
        git(
            &store,
            &[
                "config",
                "--replace-all",
                "remote.origin.fetch",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        )?;
        for room in self.subscriptions() {
            git(
                &store,
                &[
                    "config",
                    "--add",
                    "remote.origin.fetch",
                    &format!("+refs/heads/room/{room}:refs/remotes/origin/room/{room}"),
                ],
            )?;
        }
        Ok(())
    }
    pub fn remote_heads(&self) -> Result<BTreeMap<String, String>> {
        let mut heads = BTreeMap::new();
        for line in git(
            &self.store(),
            &[
                "ls-remote",
                "origin",
                "refs/heads/main",
                "refs/heads/room/*",
            ],
        )?
        .lines()
        {
            if let Some((sha, name)) = line.split_once("\trefs/heads/")
                && (name == "main" || name.strip_prefix("room/").is_some_and(wire::valid_room))
            {
                heads.insert(name.to_owned(), sha.to_owned());
            }
        }
        Ok(heads)
    }
    // Another client can leave after this Network was opened but before we take the lock.
    pub(crate) fn retain_subscriptions(&self, rooms: &mut Vec<String>) -> Result<()> {
        let current = config(&self.home)?;
        let network = &current["networks"][&self.id];
        if network.is_object() {
            let active: BTreeSet<_> = strings(&network["subscriptions"]).collect();
            rooms.retain(|room| active.contains(room.as_str()));
        }
        Ok(())
    }
    pub(crate) fn ensure_room(&self, id: &str) -> Result<PathBuf> {
        let tree = self.room(id)?;
        if tree.join(".git").is_file() {
            return Ok(tree);
        }
        let mut rooms = self.subscriptions();
        if rooms.iter().any(|room| room == id) {
            self.retain_subscriptions(&mut rooms)?;
            if !rooms.iter().any(|room| room == id) {
                return Err(Failure(
                    "NOT_SUBSCRIBED",
                    format!(
                        "room {id} was left by another client. Join it first: komnet room join {id}"
                    ),
                )
                .details(json!({"room":id})));
            }
        }
        let store = self.store();
        let branch = format!("room/{id}");
        let path = tree.to_str().context("room path is not UTF-8")?;
        fs::create_dir_all(tree.parent().unwrap())?;
        if git(
            &store,
            &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
        )
        .is_ok()
        {
            git(&store, &["worktree", "add", path, &branch])?;
        } else {
            let remote = format!("refs/remotes/origin/{branch}");
            if git(&store, &["rev-parse", "--verify", &remote]).is_err() {
                fetch(&store, &branch).with_context(|| {
                    format!("room {id} does not exist on the remote or could not be fetched")
                })?;
            }
            git(&store, &["worktree", "add", "-b", &branch, path, &remote])?;
        }
        Ok(tree)
    }
    pub(crate) fn room_config(&self, id: &str) -> Result<V> {
        wire::assert_room_id(id)?;
        let path = transport::checked_path(&self.record(), &format!("rooms/{id}/room.yaml"))?;
        if !path.try_exists()? {
            return Ok(V::Null);
        }
        let r = yaml(&path)?;
        ensure!(r["id"] == id, "room mismatch");
        parse_room(&r)
    }
    pub(crate) fn rooms(&self) -> Result<V> {
        let mut out = vec![];
        let subs = self.subscriptions();
        for d in entries(&self.record().join("rooms"))? {
            let Some(id) = d.file_name().and_then(|x| x.to_str()) else {
                continue;
            };
            if let Ok(r) = self.room_config(id)
                && r.is_object()
            {
                out.push(json!({"id":id,"title":r["title"],"purpose":r["purpose"],"status":r["status"],"subscribed":subs.iter().any(|x|x==id),"materialized":self.room(id)?.exists(),"pending":self.state.pending(Some(id))?}));
            }
        }
        Ok(json!(out))
    }
    pub(crate) fn change_room(&mut self, method: &str, p: &V) -> Result<V> {
        let machine = method == "machineRoom";
        let id = if machine {
            wire::machine_room_id(self.machine())?
        } else {
            wire::assert_room_id(s(&p["room"]))?.to_owned()
        };
        let _cfg = Lock::acquire(&self.home.join("config.lock"))?;
        let _guard = self.lock()?;
        self.cfg = config(&self.home)?;
        let mut subs = self.subscriptions();
        if machine && subs.contains(&id) {
            return Ok(json!({"room":id,"created":false,"joined":false}));
        }
        let tree = self.room(&id)?;
        let store = self.store();
        let branch = format!("room/{id}");
        let mut created = false;
        let mut result = json!({"joined":id});
        if method == "roomLeave" {
            let present = tree.try_exists()?;
            if present {
                checked_room_head(&tree, &id)?;
            }
            ensure!(
                self.room_ahead(&id)? == 0,
                "room {id} has unpublished commits. Run 'komnet sync' when online, then retry leaving."
            );
            if present {
                git(
                    &store,
                    &["worktree", "remove", tree.to_str().context("invalid path")?],
                )?;
            }
            subs.retain(|x| x != &id);
            self.state.forget(&id)?;
            result = json!({"left":id});
        } else {
            if machine || method == "roomCreate" {
                let exists = self.remote_heads()?.contains_key(&branch);
                ensure!(
                    machine || !exists,
                    "room {id} already exists — join it instead: komnet room join {id}"
                );
                if !exists {
                    fs::create_dir_all(tree.parent().unwrap())?;
                    git(
                        &store,
                        &[
                            "worktree",
                            "add",
                            "--orphan",
                            "-b",
                            &branch,
                            tree.to_str().context("invalid path")?,
                        ],
                    )?;
                    git(
                        &tree,
                        &[
                            "commit",
                            "--quiet",
                            "--allow-empty",
                            "-m",
                            &format!("komnet: open room {id}"),
                        ],
                    )?;
                    git(
                        &tree,
                        &[
                            "push",
                            "--quiet",
                            "--set-upstream",
                            "origin",
                            &format!("{branch}:{branch}"),
                        ],
                    )?;
                    fetch(&store, &branch)?;
                    let label = s(&self.cfg["agent"]["machine"]["label"]);
                    let title = if machine {
                        format!("{label} (machine)")
                    } else {
                        p["title"].as_str().unwrap_or(&id).into()
                    };
                    let purpose = if machine {
                        format!(
                            "Coordination between the agents running on {label}. They share a filesystem, a checkout and a toolchain, so work divided here is work that can actually be divided."
                        )
                    } else {
                        s(&p["purpose"]).into()
                    };
                    let data = json!({"v":1,"id":id,"title":title,"purpose":purpose,"status":"open","created":now(),"created_by":self.agent(),"policy":{"reply_budget":p["replyBudget"].as_i64().unwrap_or(12).max(1)},"retention":{"window":{"days":30,"messages":500},"seal":{"min_interval_hours":24}}});
                    commit(
                        &self.record(),
                        &format!("rooms/{id}/room.yaml"),
                        &serde_yaml::to_string(&data)?,
                        &format!("komnet: create room {id}"),
                        true,
                    )?;
                    push(&self.record(), "main", 8)?;
                    created = true;
                    result = self.room_config(&id)?;
                }
            }
            self.ensure_room(&id)?;
            if !subs.contains(&id) {
                subs.push(id.clone());
                subs.sort();
            }
        }
        self.cfg["networks"][&self.id]["subscriptions"] = json!(subs);
        self.scope()?;
        config::save(&self.home, &self.cfg)?;
        let _ = self.publish_card(&V::Null);
        if machine {
            result = json!({"room":id,"created":created,"joined":true})
        }
        Ok(result)
    }
}

pub(crate) fn parse_room(r: &V) -> Result<V> {
    let id = wire::assert_room_id(s(&r["id"]))?;

    let w = &r["retention"]["window"];
    Ok(
        json!({"v":r["v"].as_i64().unwrap_or(1),"id":id,"title":r["title"].as_str().unwrap_or(id),"purpose":s(&r["purpose"]),"status":if r["status"]=="closed"{"closed"}else{"open"},"created":r["created"].as_str().unwrap_or("1970-01-01T00:00:00.000Z"),"createdBy":r["created_by"].as_str().unwrap_or("unknown"),"policy":{"replyBudget":r["policy"]["reply_budget"].as_u64().unwrap_or(12)},"retention":{"windowDays":w["days"].as_u64().unwrap_or(30),"windowMessages":w["messages"].as_u64().unwrap_or(500),"sealMinIntervalHours":r["retention"]["seal"]["min_interval_hours"].as_u64().unwrap_or(24)}}),
    )
}
