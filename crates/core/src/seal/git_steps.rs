use super::*;
use std::io::{Read, Seek};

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
        let record = self.record();
        let matching = clean_tracked(&record, "main")?;
        let base = if let Some(head) = &matching {
            head.clone()
        } else {
            self.repair_legacy_record()?;
            git(&record, &["rev-parse", "HEAD"])?
        };
        let stage = self.dir.join("seal-main");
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
        let result = (|| {
            if matching.is_none() {
                // Never rebase a merge that pins the room's full history.
                let origin = "refs/remotes/origin/main";
                merge(&stage, origin, &format!("komnet: reconcile {origin}"), &[])?;
            }
            action(stage)
        })();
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
fn rollback_on_error<T>(
    tree: &Path,
    before: &str,
    change: impl FnOnce() -> Result<T>,
) -> Result<T> {
    match change() {
        Ok(v) => Ok(v),
        Err(error) => {
            git(tree, &["reset", "--hard", "--quiet", before])
                .with_context(|| format!("failed to roll back after {error}"))?;
            Err(error)
        }
    }
}

// Return the common commit only when this worktree matches the fetched ref.
// Inspect HEAD after aborting any interrupted operation, which can move it.
fn clean_tracked(tree: &Path, branch: &str) -> Result<Option<String>> {
    let remote = format!("refs/remotes/origin/{branch}^{{commit}}");
    let info = git(
        tree,
        &["rev-parse", "--absolute-git-dir", "--verify", &remote],
    )?;
    let (dir, upstream) = info.rsplit_once('\n').context("missing upstream commit")?;
    let dir = Path::new(dir);
    if dir.join("rebase-merge").try_exists()? || dir.join("rebase-apply").try_exists()? {
        git(tree, &["rebase", "--abort"])?;
    }
    if dir.join("MERGE_HEAD").try_exists()? {
        git(tree, &["merge", "--abort"])?;
    }
    let status = raw(
        tree,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "-z",
            "--untracked-files=no",
        ],
    )?;
    let mut rows = status.split_terminator('\0');
    let head = rows
        .next()
        .and_then(|line| line.strip_prefix("# branch.oid "))
        .context("missing worktree HEAD")?;
    ensure!(
        rows.next()
            .and_then(|line| line.strip_prefix("# branch.head "))
            == Some(branch),
        "unexpected transport branch while sealing {branch}"
    );
    if rows.any(|line| !line.starts_with("# ")) {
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
    Ok((head == upstream).then(|| head.to_owned()))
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
    fn refresh_room(&self, branches: &[&str]) -> Result<(exclusive::Step<'_>, String)> {
        self.fetch(branches)?;
        let guard = self.step()?;
        if let Some(head) = clean_tracked(&self.tree, &self.branch)? {
            return Ok((guard, head));
        }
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
        Ok((guard, git(&self.tree, &["rev-parse", "HEAD"])?))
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
        self.read_lease().map(Some)
    }

    fn read_lease(&self) -> Result<Lease> {
        let path = &self.lock_path;
        let bytes = git(&self.tree, &["show", &format!("{}:{path}", self.remote)])?;
        let lease: Lease = serde_json::from_str(&bytes).context("malformed seal lock")?;
        ensure!(
            millis(&lease.acquired_at).is_some() && millis(&lease.expires_at).is_some(),
            "malformed seal lock at {path}"
        );
        Ok(lease)
    }

    fn write_lease(&self, head: &str, lease: &Lease, action: &str) -> Result<()> {
        rollback_on_error(&self.tree, head, || {
            let data = serde_json::to_string_pretty(lease)? + "\n";
            transport::commit_file(
                &self.tree,
                &self.lock_path,
                &data,
                &format!("komnet: {action} seal lock for {}", self.id),
                false,
            )?;
            push_lock(&self.tree, &self.branch)
        })
    }

    // The network lock is intentionally released between Git steps. Keep a
    // separate, per-room file locked throughout the seal, including fetches.
    // A crash releases the OS lock but leaves proof of which lease we wrote.
    pub(super) fn local_lease(&self) -> Result<Option<fs::File>> {
        let path = self.net.dir.join(format!("seal-{}.lease", self.id));
        ensure!(!path.is_symlink(), "unexpected seal lease symlink");
        let owner = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match owner.try_lock() {
            Ok(()) => Ok(Some(owner)),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    pub(super) fn acquire(&self, owner: &mut fs::File) -> Result<Option<Lease>> {
        let outcome = retry(3, || {
            let (_guard, head) = self.refresh_room(&[&self.branch])?;
            if let Some(lock) = self.remote_lease()?
                && millis(&lock.expires_at).is_some_and(|t| t > Utc::now().timestamp_millis())
            {
                if lock.holder == self.net.agent()
                    && let Some(token) = &lock.token
                    && !token.is_empty()
                {
                    owner.rewind()?;
                    let mut saved = Vec::new();
                    owner.take(token.len() as u64 + 1).read_to_end(&mut saved)?;
                    if saved == token.as_bytes() {
                        return Ok(Some(lock));
                    }
                }
                if let Some(gate) = self.gate {
                    gate.log(format!(
                        "[{}] seal lock held by {} until {}",
                        self.id, lock.holder, lock.expires_at
                    ));
                }
                return Ok(None);
            }
            let token = uuid::Uuid::new_v4().to_string();
            owner.rewind()?;
            owner.set_len(0)?;
            owner.write_all(token.as_bytes())?;
            owner.sync_data()?;
            let lease = Lease {
                v: 2,
                holder: self.net.agent().into(),
                token: Some(token),
                acquired_at: now(),
                expires_at: self.lease_expiry()?,
            };
            self.write_lease(&head, &lease, "acquire")?;
            Ok(Some(lease))
        });
        match outcome {
            Err(e) if transport::non_ff(&e.to_string()) => Ok(None),
            other => other,
        }
    }

    pub(super) fn renew(&self, lease: &Lease) -> Result<()> {
        retry(5, || {
            let (_guard, head) = self.refresh_room(&[&self.branch])?;
            self.require_lease(lease)?;
            let refreshed = Lease {
                expires_at: self.lease_expiry()?,
                ..lease.clone()
            };
            self.write_lease(&head, &refreshed, "renew")
        })
    }

    pub(super) fn release(&self, lease: &Lease, clear: bool) -> Result<()> {
        retry(5, || {
            let (_guard, head) = self.refresh_room(&[&self.branch])?;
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
            rollback_on_error(&self.tree, &head, || {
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
        let remote = self
            .read_lease()
            .with_context(|| format!("seal lock for {} is no longer valid", self.id))?;
        ensure!(
            lease.token.is_some()
                && remote.token == lease.token
                && remote.holder == lease.holder
                && millis(&remote.expires_at).is_some_and(|t| t > Utc::now().timestamp_millis()),
            "seal lock for {} is no longer valid",
            self.id
        );
        Ok(())
    }

    pub(super) fn publish_plan(&self, tx: &Transaction) -> Result<()> {
        rollback_on_error(&self.tree, &tx.source_head, || {
            let data = serde_json::to_string_pretty(tx)? + "\n";
            transport::commit_file(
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
            let (_guard, _) = self.refresh_room(&["main", &self.branch])?;
            self.require_lease(lease)?;
            self.require_plan(tx)?;
            self.net.stage_record(|record| {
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
            let (_guard, head) = self.refresh_room(&["main", &self.branch])?;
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
            rollback_on_error(&self.tree, &head, || {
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
