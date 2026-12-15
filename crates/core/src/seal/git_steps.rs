use super::*;

impl Network {
    /// A killed process may leave a raw merge or half a digest in the
    /// registered scratch worktree. Neither state ever reaches local main,
    /// so the ordinary outbox cannot publish or rebase a partial seal.
    pub(crate) fn repair_record_stage(&self) -> Result<bool> {
        let stage = self.dir.join("seal-main");
        ensure!(!stage.is_symlink(), "unexpected seal worktree symlink");
        if !stage.try_exists()? {
            return Ok(false);
        }
        if !stage.join(".git").is_file() {
            fs::remove_dir(&stage).context("unrecognised seal worktree")?;
            return Ok(true);
        }
        let gitdir = fs::canonicalize(git(&stage, &["rev-parse", "--absolute-git-dir"])?)?;
        ensure!(
            gitdir.starts_with(self.store().canonicalize()?.join("worktrees"))
                && git(&stage, &["rev-parse", "--abbrev-ref", "HEAD"])? == "HEAD",
            "expected a private detached seal worktree"
        );
        git(
            &self.store(),
            &[
                "worktree",
                "remove",
                "--force",
                stage.to_str().context("invalid stage path")?,
            ],
        )?;
        Ok(true)
    }
    /// Legacy v2 made the raw room merge on local main. Only its exact
    /// unpublished two-parent tip may be rewound, after matching the room
    /// transaction and checking that the merge adds no unrelated changes.
    pub(crate) fn repair_legacy_record(&self) -> Result<bool> {
        let record = self.record();
        let range = "refs/remotes/origin/main..HEAD";
        let subject = git(&record, &["log", "-1", "--format=%s", range])?;
        let Some((room, id)) = subject
            .strip_prefix("komnet: seal ")
            .and_then(|line| line.split_once(" transaction "))
        else {
            return Ok(false);
        };
        let tx_path = wire::seal_transaction_path(room)?;
        let parents = git(&record, &["log", "-1", "--format=%P"])?;
        ensure!(
            parents.split_whitespace().count() == 2,
            "unexpected interrupted seal parents"
        );
        let body = git(&record, &["show", &format!("HEAD^2:{tx_path}")])?;
        let tx = Transaction::parse(room, body.as_bytes())?;
        ensure!(tx.id == id, "unexpected interrupted seal transaction");
        git(
            &record,
            &["merge-base", "--is-ancestor", &tx.source_head, "HEAD^2"],
        )?;
        let changes = git(
            &record,
            &["diff", "--no-renames", "--name-only", "HEAD^1", "HEAD"],
        )?;
        let prefix = format!("rooms/{room}/");
        ensure!(
            changes.lines().all(|p| p.starts_with(&prefix)
                && (wire::is_message_path(p)
                    || p == tx_path
                    || p == format!("{prefix}.seal/lock.json"))),
            "interrupted seal includes unrelated writes"
        );
        ensure!(
            git(&record, &["symbolic-ref", "HEAD"])? == "refs/heads/main",
            "expected main"
        );
        clean_tracked(&record, "main")?;
        git(&record, &["reset", "--quiet", "--hard", "HEAD^1"])?;
        Ok(true)
    }
    fn stage_record<T>(&self, action: impl FnOnce(PathBuf) -> Result<T>) -> Result<T> {
        self.repair_record_stage()?;
        self.repair_legacy_record()?;
        let stage = self.dir.join("seal-main");
        let base = git(&self.record(), &["rev-parse", "HEAD"])?;
        git(
            &self.store(),
            &[
                "worktree",
                "add",
                "--quiet",
                "--detach",
                stage.to_str().context("invalid stage path")?,
                &base,
            ],
        )?;
        let result = action(stage);
        let cleaned = self.repair_record_stage();
        let value = result?;
        cleaned?;
        Ok(value)
    }

    /// Drop only plans whose entire unpublished history changes seal controls.
    /// A single queued message, even if later removed, keeps the history intact.
    pub(crate) fn repair_seal(&self, room: &str) -> Result<usize> {
        let tree = self.room(room)?;
        let upstream = format!("refs/remotes/origin/room/{room}");
        if !tree.exists() || git(&tree, &["rev-parse", "--verify", &upstream]).is_err() {
            return Ok(0);
        }
        let range = format!("{upstream}..HEAD");
        let commits = git(&tree, &["rev-list", &range])?;
        if commits.is_empty() {
            return Ok(0);
        }
        let controls = [
            wire::seal_transaction_path(room)?,
            wire::seal_lock_path(room)?,
        ];
        let paths = git(
            &tree,
            &[
                "log",
                "--no-renames",
                "--name-only",
                "--format=",
                "--diff-merges=first-parent",
                &range,
            ],
        )?;
        if paths.is_empty()
            || paths
                .lines()
                .any(|line| !line.is_empty() && !controls.iter().any(|p| p == line))
        {
            return Ok(0);
        }
        git(&tree, &["reset", "--hard", "--quiet", &upstream])?;
        Ok(commits.lines().count())
    }
}

// All mutation closures are entered under the per-network lock after fetching.
// On rejection, undo only this unpublished step. An initial fast-forward and
// earlier queued commits remain reachable, including after a lost push reply.
fn rollback_on_error<T>(tree: &Path, change: impl FnOnce() -> Result<T>) -> Result<T> {
    let before = git(tree, &["rev-parse", "HEAD"])?;
    match change() {
        Ok(v) => Ok(v),
        Err(error) => {
            git(tree, &["reset", "--hard", "--quiet", &before])
                .with_context(|| format!("failed to roll back after {error}"))?;
            Err(error)
        }
    }
}

fn clean_tracked(tree: &Path, branch: &str) -> Result<()> {
    for (state, action) in [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
    ] {
        let path = git(tree, &["rev-parse", "--git-path", state])?;
        if tree.join(path).exists() {
            git(tree, &[action, "--abort"])?;
        }
    }
    ensure!(
        git(tree, &["symbolic-ref", "--short", "HEAD"])? == branch,
        "unexpected transport branch while sealing {branch}"
    );
    if !git(tree, &["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        git(
            tree,
            &[
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
                ".",
            ],
        )?;
    }
    Ok(())
}

fn commit_index(tree: &Path, message: &str) -> Result<()> {
    git(tree, &["commit", "--quiet", "-m", message])?;
    Ok(())
}

fn remove_paths(tree: &Path, paths: &[&str]) -> Result<()> {
    for group in paths.chunks(100) {
        let mut args = vec!["rm", "--quiet", "--ignore-unmatch", "--"];
        args.extend_from_slice(group);
        git(tree, &args)?;
    }
    Ok(())
}

fn push_lock(tree: &Path, branch: &str) -> Result<()> {
    transport::repo_step(
        tree,
        &["push", "--quiet", "origin", &format!("{branch}:{branch}")],
        &json!({"method":"pushCompareAndSwap","args":[tree, branch, "origin"],"value":true}),
    )?;
    Ok(())
}

fn push_preserving(tree: &Path, branch: &str) -> Result<()> {
    let refspec = if branch == "main" {
        "HEAD:main".to_owned()
    } else {
        format!("{branch}:{branch}")
    };
    transport::repo_step(
        tree,
        &["push", "--quiet", "origin", &refspec],
        &json!({"method":"pushPreservingMerges","args":[tree, branch, {"remote":"origin"}],
            "value":{"attempts":1,"rebased":false}}),
    )?;
    Ok(())
}

fn retry<T>(attempts: u32, mut op: impl FnMut() -> Result<T>) -> Result<T> {
    for n in 1..attempts {
        match op() {
            Err(e) if transport::non_ff(&e.to_string()) => {
                thread::sleep(Duration::from_millis(transport::backoff(n, 50, 500)));
            }
            result => return result,
        }
    }
    op()
}

fn merge(record: &Path, revision: &str, subject: &str, controls: &[&str]) -> Result<()> {
    let result = transport::repo_step(
        record,
        &[
            "merge",
            "--quiet",
            "--no-edit",
            "--allow-unrelated-histories",
            "-X",
            "no-renames",
            "-m",
            subject,
            revision,
        ],
        &json!({"method":"merge","args":[record, revision, {
            "allowUnrelatedHistories":true,"message":subject,"deleteConflicts":controls
        }]}),
    );
    if let Err(e) = result {
        let conflicts = git(record, &["diff", "--name-only", "--diff-filter=U"])?;
        let paths: Vec<_> = conflicts.lines().collect();
        if paths.is_empty() || paths.iter().any(|path| !controls.contains(path)) {
            return Err(e);
        }
        remove_paths(record, &paths)?;
        commit_index(record, subject)?;
    }
    Ok(())
}

impl Room<'_> {
    fn refresh_room(&self) -> Result<exclusive::Step<'_>> {
        fetch(&self.net.store(), &self.branch)?;
        let guard = self.step()?;
        clean_tracked(&self.tree, &self.branch)?;
        let count = self.net.repair_seal(self.id)?;
        if count > 0
            && let Some(gate) = self.gate
        {
            gate.log(format!(
                "[{}] dropped {count} unpublished seal commit(s)",
                self.id
            ));
        }
        refresh(&self.tree, &self.branch)?;
        Ok(guard)
    }

    fn remote_lease(&self) -> Result<Option<Lease>> {
        let path = &self.lock_path;
        if git(
            &self.tree,
            &["ls-tree", "--name-only", &self.remote, "--", path],
        )?
        .is_empty()
        {
            return Ok(None);
        }
        let bytes = git(&self.tree, &["show", &format!("{}:{path}", self.remote)])?;
        let lease: Lease = serde_json::from_str(&bytes).context("malformed seal lock")?;
        ensure!(
            millis(&lease.acquired_at).is_some() && millis(&lease.expires_at).is_some(),
            "malformed seal lock at {path}"
        );
        Ok(Some(lease))
    }

    fn write_lease(&self, lease: &Lease, action: &str) -> Result<()> {
        rollback_on_error(&self.tree, || {
            let data = serde_json::to_string_pretty(lease)? + "\n";
            commit(
                &self.tree,
                &self.lock_path,
                &data,
                &format!("komnet: {action} seal lock for {}", self.id),
                false,
            )?;
            push_lock(&self.tree, &self.branch)
        })
    }

    pub(super) fn acquire(&self) -> Result<Option<Lease>> {
        let outcome = retry(3, || {
            let _guard = self.refresh_room()?;
            if let Some(lock) = self.remote_lease()?
                && millis(&lock.expires_at).is_some_and(|t| t > Utc::now().timestamp_millis())
            {
                if let Some(gate) = self.gate {
                    gate.log(format!(
                        "[{}] seal lock held by {} until {}",
                        self.id, lock.holder, lock.expires_at
                    ));
                }
                return Ok(
                    (lock.holder == self.net.agent() && lock.token.is_some()).then_some(lock)
                );
            }
            let lease = Lease {
                v: 2,
                holder: self.net.agent().into(),
                token: Some(uuid::Uuid::new_v4().to_string()),
                acquired_at: now(),
                expires_at: self.lease_expiry()?,
            };
            self.write_lease(&lease, "acquire")?;
            Ok(Some(lease))
        });
        match outcome {
            Err(e) if transport::non_ff(&e.to_string()) => Ok(None),
            other => other,
        }
    }

    pub(super) fn renew(&self, lease: &Lease) -> Result<()> {
        retry(5, || {
            let _guard = self.refresh_room()?;
            self.require_lease(lease)?;
            let refreshed = Lease {
                expires_at: self.lease_expiry()?,
                ..lease.clone()
            };
            self.write_lease(&refreshed, "renew")
        })
    }

    pub(super) fn release(&self, lease: &Lease, clear: bool) -> Result<()> {
        retry(5, || {
            let _guard = self.refresh_room()?;
            let Some(remote) = self.remote_lease()? else {
                return Ok(());
            };
            if lease.token.is_none() || lease.token != remote.token || lease.holder != remote.holder
            {
                return Ok(());
            }
            let mut paths = vec![self.lock_path.as_str()];
            if clear {
                paths.push(&self.transaction_path);
            }
            rollback_on_error(&self.tree, || {
                remove_paths(&self.tree, &paths)?;
                commit_index(
                    &self.tree,
                    &format!("komnet: release seal lock for {}", self.id),
                )?;
                push_lock(&self.tree, &self.branch)
            })
        })
    }

    pub(super) fn require_lease(&self, lease: &Lease) -> Result<()> {
        ensure!(
            lease.token.is_some()
                && self
                    .remote_lease()?
                    .is_some_and(|remote| remote.token == lease.token
                        && remote.holder == lease.holder
                        && millis(&remote.expires_at)
                            .is_some_and(|t| t > Utc::now().timestamp_millis())),
            "seal lock for {} is no longer valid",
            self.id
        );
        Ok(())
    }

    pub(super) fn publish_plan(&self, tx: &Transaction) -> Result<()> {
        rollback_on_error(&self.tree, || {
            let data = serde_json::to_string_pretty(tx)? + "\n";
            commit(
                &self.tree,
                &self.transaction_path,
                &data,
                &format!("komnet: plan seal {} for {}", tx.id, self.id),
                true,
            )?;
            push_preserving(&self.tree, &self.branch)
        })
    }

    fn require_plan(&self, tx: &Transaction) -> Result<()> {
        let data = git(
            &self.tree,
            &[
                "show",
                &format!("{}:{}", self.remote, self.transaction_path),
            ],
        )?;
        let current: Transaction = serde_json::from_str(&data)?;
        ensure!(
            current == *tx,
            "the seal transaction changed before completion"
        );
        git(
            &self.tree,
            &["merge-base", "--is-ancestor", &tx.source_head, &self.remote],
        )
        .context("pinned source is outside the room history")?;
        Ok(())
    }

    pub(super) fn publish_record(
        &self,
        tx: &Transaction,
        plan: &Plan,
        lease: &Lease,
    ) -> Result<usize> {
        let live_record = self.net.record();
        retry(5, || {
            fetch(&self.net.store(), "main")?;
            let _guard = self.refresh_room()?;
            self.require_lease(lease)?;
            self.require_plan(tx)?;
            clean_tracked(&live_record, "main")?;
            let origin = "refs/remotes/origin/main";
            self.net.stage_record(|record| {
                // Never rebase a merge that pins the room's full history.
                merge(&record, origin, &format!("komnet: reconcile {origin}"), &[])?;
                let controls = [self.lock_path.as_str(), self.transaction_path.as_str()];
                merge(
                    &record,
                    &self.branch,
                    &format!("komnet: seal {} transaction {}", self.id, tx.id),
                    &controls,
                )?;
                let promoted = digest::write(&record, self.id, tx, plan)?;
                let paths = git(
                    &record,
                    &["ls-files", "--", &format!("rooms/{}/msg/", self.id)],
                )?;
                let mut raw: Vec<_> = paths.lines().filter(|p| wire::is_message_path(p)).collect();
                raw.extend(controls);
                remove_paths(&record, &raw)?;
                if !git(&record, &["diff", "--cached", "--name-only"])?.is_empty() {
                    commit_index(
                        &record,
                        &format!("komnet: record seal transaction {}", tx.id),
                    )?;
                }
                self.require_lease(lease)?;
                push_preserving(&record, "main")?;
                let durable = git(&record, &["rev-parse", "HEAD"])?;
                git(&live_record, &["merge", "--quiet", "--ff-only", &durable])?;
                Ok(promoted)
            })
        })
    }

    pub(super) fn verify_record(&self, tx: &Transaction) -> Result<()> {
        let record = self.net.record();
        let origin = "refs/remotes/origin/main";
        git(
            &record,
            &["merge-base", "--is-ancestor", &tx.source_head, origin],
        )
        .context("raw source commit is not reachable from main")?;
        for path in tx.paths(self.id)? {
            let content =
                git(&record, &["show", &format!("{origin}:{path}")]).with_context(|| {
                    format!("seal transaction {} has no durable digest at {path}", tx.id)
                })?;
            ensure!(
                content.starts_with(&format!("<!-- komnet-seal: {} -->", tx.id))
                    && content.contains(&tx.source_head),
                "digest does not reference the seal transaction source at {path}"
            );
        }
        Ok(())
    }

    pub(super) fn prune(&self, tx: &Transaction, plan: &Plan, lease: &Lease) -> Result<usize> {
        let names = plan
            .messages
            .iter()
            .map(|m| wire::message_path(&m["header"]))
            .collect::<Result<Vec<_>>>()?;
        let paths: Vec<_> = names.iter().map(String::as_str).collect();
        retry(5, || {
            fetch(&self.net.store(), "main")?;
            let _guard = self.refresh_room()?;
            self.require_lease(lease)?;
            self.require_plan(tx)?;
            self.verify_record(tx)?;
            // Reject changed or missing source messages. Only files byte-identical
            // to the pinned source may leave the room in this transaction.
            for chunk in paths.chunks(100) {
                let mut args = vec!["diff", "--quiet", &tx.source_head, "HEAD", "--"];
                args.extend_from_slice(chunk);
                git(&self.tree, &args).context("seal source messages changed")?;
            }
            rollback_on_error(&self.tree, || {
                self.require_lease(lease)?;
                remove_paths(&self.tree, &paths)?;
                commit_index(
                    &self.tree,
                    &format!(
                        "komnet: prune seal transaction {} ({} message(s))",
                        tx.id,
                        paths.len()
                    ),
                )?;
                push_preserving(&self.tree, &self.branch)
            })?;
            Ok(self.net.live(self.id)?.len())
        })
    }
}
