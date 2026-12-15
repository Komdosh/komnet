//! Repo supports an injected, possibly subclassed GitRunner and JS retry hooks.
//! The Rust future yields only at those callback boundaries. No JS object or
//! worker thread is held by Rust while a callback runs.
use super::*;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::task::{Context as TaskContext, Poll, Waker};

#[derive(Default)]
struct Exchange {
    request: Option<V>,
    response: Option<V>,
}
struct Job {
    io: Arc<Mutex<Exchange>>,
    future: Pin<Box<dyn Future<Output = Result<V>> + Send>>,
}
static JOBS: LazyLock<Mutex<BTreeMap<String, Job>>> = LazyLock::new(Mutex::default);

#[derive(Debug)]
struct CallbackError(V);
impl std::fmt::Display for CallbackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(s(&self.0["message"]))
    }
}
impl std::error::Error for CallbackError {}

fn advance(id: String, mut job: Job) -> Result<V> {
    match job
        .future
        .as_mut()
        .poll(&mut TaskContext::from_waker(Waker::noop()))
    {
        Poll::Pending => {
            let request = job
                .io
                .lock()
                .unwrap()
                .request
                .take()
                .context("missing runner request")?;
            JOBS.lock().unwrap().insert(id.clone(), job);
            Ok(json!({"job":id,"request":request}))
        }
        Poll::Ready(Ok(value)) => Ok(json!({"value":value})),
        Poll::Ready(Err(e)) => match e.downcast::<CallbackError>() {
            Ok(err) => Ok(json!({"failure":err.0})),
            Err(e) => Err(e),
        },
    }
}

pub(super) fn start(args: &[V]) -> Result<V> {
    let io = Arc::<Mutex<Exchange>>::default();
    let repo = Repo {
        io: io.clone(),
        dir: args
            .first()
            .and_then(V::as_str)
            .context("missing git dir")?
            .into(),
    };
    let name = s(args.get(1).context("missing repo method")?).to_owned();
    let params = args.get(2).cloned().unwrap_or_default();
    let future = Box::pin(async move { repo.execute(&name, arr(&params)).await });
    advance(wire::ulid(), Job { io, future })
}

pub(super) fn resume(id: &str, response: V) -> Result<V> {
    let job = JOBS
        .lock()
        .unwrap()
        .remove(id)
        .context("unknown runner request")?;
    job.io.lock().unwrap().response = Some(response);
    advance(id.to_owned(), job)
}

struct Repo {
    dir: String,
    io: Arc<Mutex<Exchange>>,
}

fn error_info(error: &anyhow::Error) -> &V {
    error
        .downcast_ref::<CallbackError>()
        .map(|e| &e.0)
        .unwrap_or(&V::Null)
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.split('\n').filter(|l| !l.is_empty())
}

impl Repo {
    async fn callback(&self, request: V) -> Result<V> {
        self.io.lock().unwrap().request = Some(request);
        poll_fn(|_| match self.io.lock().unwrap().response.take() {
            None => Poll::Pending,
            Some(mut value) if value["error"].is_object() => {
                Poll::Ready(Err(CallbackError(value["error"].take()).into()))
            }
            Some(mut value) => Poll::Ready(Ok(value["value"].take())),
        })
        .await
    }

    async fn command(&self, dir: &str, argv: &[&str], input: Option<&str>) -> Result<String> {
        let mut options = json!({"cwd":dir});
        if matches!(
            argv.first(),
            Some(&"clone" | &"fetch" | &"push" | &"ls-remote")
        ) {
            options["timeoutMs"] = json!(120_000);
        }
        if let Some(text) = input {
            options["input"] = json!(text);
        }
        let reply = self
            .callback(json!({"method":"run","args":argv,"options":options}))
            .await?;
        Ok(s(&reply["stdout"]).to_owned())
    }
    async fn run(&self, dir: &str, argv: &[&str]) -> Result<String> {
        self.command(dir, argv, None).await
    }
    async fn text(&self, dir: &str, argv: &[&str]) -> Result<String> {
        Ok(self.run(dir, argv).await?.trim().to_owned())
    }
    async fn optional(&self, dir: &str, argv: &[&str]) -> Result<Option<String>> {
        match self.text(dir, argv).await {
            Ok(out) => Ok(Some(out)),
            Err(e) if error_info(&e)["name"] == "GitError" => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn heads(&self, name: &str, remote: &str, patterns: &V) -> Result<V> {
        let mut args = vec!["ls-remote", remote];
        match name {
            "lsRemoteHeads" => args.extend(["refs/heads/main", wire::ROOM_REF_GLOB]),
            "lsRemoteRooms" => args.push(wire::ROOM_REF_GLOB),
            _ => args.extend(strings(patterns)),
        }
        let mut refs = vec![];
        let mut main = None;
        let mut rooms = vec![];
        let output = self.run(&self.dir, &args).await?;
        for line in lines(&output) {
            if let Some((sha, reference)) = line.split_once('\t') {
                if name == "lsRemote" {
                    refs.push(json!({"ref":reference,"sha":sha}));
                } else if reference == "refs/heads/main" {
                    main = Some(sha);
                } else if let Some(id) = wire::room_id_from_ref(reference) {
                    rooms.push(json!([id, sha]));
                }
            }
        }
        Ok(match name {
            "lsRemote" => V::Array(refs),
            "lsRemoteRooms" => V::Array(rooms),
            _ => json!({"rooms":rooms,"main":main}),
        })
    }

    async fn diff(&self, from: &V, to: &str, pathspec: &V, added: bool) -> Result<V> {
        let initial = from.is_null() && added;
        let mut args = if initial {
            vec!["ls-tree", "-r", "--name-only", "-z", to]
        } else {
            vec!["diff", "--name-status", "-z", s(from), to]
        };
        if let Some(path) = pathspec.as_str() {
            args.extend(["--", path]);
        }
        let stdout = self.run(&self.dir, &args).await?;
        let mut fields = stdout.split('\0').filter(|v| !v.is_empty());
        if initial {
            return Ok(json!(fields.collect::<Vec<_>>()));
        }
        let mut out = Vec::new();
        while let Some(code) = fields.next() {
            let status = match code.as_bytes()[0] {
                b'A' => "added",
                b'M' => "modified",
                b'D' => "deleted",
                b'R' => {
                    fields.next();
                    "renamed"
                }
                b'C' => {
                    fields.next();
                    "other"
                }
                _ => "other",
            };
            let Some(path) = fields.next() else { break };
            if !added {
                out.push(json!({"status":status,"path":path}));
            } else if status == "added" {
                out.push(json!(path));
            }
        }
        Ok(V::Array(out))
    }

    async fn log(&self, reference: &str, path: &str, opts: &V) -> Result<V> {
        let mut args = vec![
            "log",
            "--diff-filter=A",
            "--format=commit:%H%x1f%ae%x1f%an",
            "--name-only",
            reference,
        ];
        let since = format!("--since={}", s(&opts["since"]));
        let count = format!("--max-count={}", opts["maxCount"]);
        if opts["since"].is_string() {
            args.push(&since);
        }
        if opts["maxCount"].is_number() {
            args.push(&count);
        }
        args.extend(["--", path]);
        let output = self.run(&self.dir, &args).await?;
        let mut results = vec![];
        let (mut commit, mut email, mut author) = ("", "", "");
        for line in lines(&output) {
            if let Some(fields) = line.strip_prefix("commit:") {
                let mut it = fields.splitn(3, '\u{1f}');
                commit = it.next().unwrap_or_default();
                email = it.next().unwrap_or_default();
                author = it.next().unwrap_or_default();
            } else if !commit.is_empty() {
                results.push(
                    json!({"commit":commit,"path":line,"authorEmail":email,"authorName":author}),
                );
            }
        }
        Ok(V::Array(results))
    }

    async fn discard(&self, tree: &str, path: &str) -> Result<()> {
        let absolute = relative(Path::new(tree), path)?;
        if self
            .optional(
                tree,
                &["rev-parse", "--verify", "--quiet", &format!("HEAD:{path}")],
            )
            .await?
            .is_some()
        {
            self.run(tree, &["checkout", "HEAD", "--", path]).await?;
        } else {
            self.run(
                tree,
                &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", path],
            )
            .await?;
            match fs::remove_file(absolute) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => (),
            }
        }
        Ok(())
    }

    async fn commit_file(
        &self,
        tree: &str,
        path: &str,
        contents: &str,
        message: &str,
    ) -> Result<V> {
        let absolute = relative(Path::new(tree), path)?;
        fs::create_dir_all(absolute.parent().context("invalid file path")?)?;
        let result = async {
            fs::write(absolute, contents)?;
            self.run(tree, &["add", "--", path]).await?;
            self.command(
                tree,
                &["commit", "--quiet", "-F", "-", "--", path],
                Some(message),
            )
            .await
        }
        .await;
        if let Err(e) = result {
            let _ = self.discard(tree, path).await;
            return Err(e);
        }
        Ok(json!(self.text(tree, &["rev-parse", "HEAD"]).await?))
    }

    async fn state(&self, tree: &str) -> Result<(Vec<String>, bool)> {
        let status = self
            .run(
                tree,
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--untracked-files=all",
                ],
            )
            .await?;
        let mut dirty = Vec::new();
        let mut detached = false;
        for line in lines(&status) {
            if line == "# branch.head (detached)" {
                detached = true;
                continue;
            }
            if let Some(file) = line.strip_prefix("? ") {
                dirty.push(file.to_owned());
                continue;
            }
            let n = match line.get(..2) {
                Some("1 ") => 8,
                Some("2 ") => 9,
                Some("u ") => 10,
                _ => continue,
            };
            if let Some(path) = line.split('\t').next().unwrap().splitn(n + 1, ' ').nth(n) {
                dirty.push(path.to_owned());
            }
        }
        Ok((dirty, detached))
    }

    async fn reset(&self, tree: &str, sha: &str) -> Result<()> {
        for command in ["rebase", "merge"] {
            let _ = self.run(tree, &[command, "--abort"]).await;
        }
        self.run(tree, &["reset", "--hard", "--quiet", sha]).await?;
        self.run(tree, &["clean", "-fd", "--quiet"]).await?;
        Ok(())
    }
    async fn remove(&self, tree: &str, paths: &[&str]) -> Result<usize> {
        for chunk in paths.chunks(200) {
            let mut args = vec!["rm", "--quiet", "--ignore-unmatch", "--"];
            args.extend_from_slice(chunk);
            self.run(tree, &args).await?;
        }
        Ok(paths.len())
    }
    async fn merge(&self, tree: &str, reference: &str, options: &V) -> Result<()> {
        let mut args = vec!["merge", "--no-edit", "--quiet", "-X", "no-renames"];
        if options["allowUnrelatedHistories"] == true {
            args.push("--allow-unrelated-histories");
        }
        if let Some(message) = options["message"].as_str() {
            args.extend(["-m", message]);
        }
        args.push(reference);
        if let Err(e) = self.run(tree, &args).await {
            let raw = self
                .run(tree, &["diff", "--name-only", "--diff-filter=U"])
                .await
                .unwrap_or_default();
            let conflicts: Vec<_> = lines(&raw).collect();
            let allowed: BTreeSet<_> = strings(&options["deleteConflicts"]).collect();
            let info = error_info(&e);
            let detail =
                format!("{}{}", s(&info["stdout"]), s(&info["stderr"])).to_ascii_lowercase();
            if info["name"] == "GitError"
                && (detail.contains("conflict") || detail.contains("automatic merge failed"))
                && !conflicts.is_empty()
                && conflicts.iter().all(|p| allowed.contains(p))
            {
                self.remove(tree, &conflicts).await?;
                self.run(tree, &["commit", "--quiet", "--no-edit"]).await?;
            } else {
                let _ = self.run(tree, &["merge", "--abort"]).await;
                return Err(e);
            }
        }
        Ok(())
    }
    async fn rebase(&self, tree: &str, reference: &str) -> Result<()> {
        if let Err(e) = self.run(tree, &["rebase", reference]).await {
            let _ = self.run(tree, &["rebase", "--abort"]).await;
            return Err(e);
        }
        Ok(())
    }
    async fn ancestor(&self, from: &str, to: &str) -> Result<bool> {
        match self
            .run(&self.dir, &["merge-base", "--is-ancestor", from, to])
            .await
        {
            Ok(_) => Ok(true),
            Err(e) if error_info(&e)["exitCode"] == 1 => Ok(false),
            Err(e) => Err(e),
        }
    }
    async fn sync(&self, tree: &str, reference: &str, preserve: bool) -> Result<V> {
        let local = self.text(tree, &["rev-parse", "HEAD"]).await?;
        let target = self
            .optional(
                tree,
                &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
            )
            .await?;
        let Some(remote) = target.filter(|id| *id != local) else {
            return Ok(json!("up-to-date"));
        };
        if preserve {
            if self.ancestor(&local, &remote).await? {
                self.run(tree, &["merge", "--ff-only", "--quiet", reference])
                    .await?;
            } else if !self.ancestor(&remote, &local).await? {
                self.merge(
                    tree,
                    reference,
                    &json!({"message":format!("komnet: reconcile {reference}")}),
                )
                .await?;
            }
            return Ok(V::Null);
        }
        match self
            .run(tree, &["merge", "--ff-only", "--quiet", reference])
            .await
        {
            Ok(_) => Ok(json!("fast-forwarded")),
            Err(e) if error_info(&e)["name"] == "GitError" => {
                self.rebase(tree, reference).await?;
                Ok(json!("rebased"))
            }
            Err(e) => Err(e),
        }
    }
    async fn push(&self, tree: &str, branch: &str, opts: &V, preserve: bool) -> Result<V> {
        let remote = opts["remote"].as_str().unwrap_or("origin");
        let attempts = opts["maxAttempts"]
            .as_u64()
            .unwrap_or(if preserve { 5 } else { 8 });
        let base = opts["backoffBaseMs"].as_f64().unwrap_or(200.0);
        let cap = opts["backoffCapMs"]
            .as_f64()
            .unwrap_or(if preserve { 5000.0 } else { 15000.0 });
        let mut rebased = false;
        let mut cause = V::Null;
        for attempt in 1..=attempts {
            let result = self
                .run(
                    tree,
                    &["push", "--quiet", remote, &format!("{branch}:{branch}")],
                )
                .await;
            let Err(e) = result else {
                return Ok(json!({"attempts":attempt,"rebased":rebased}));
            };
            let error = error_info(&e);
            let kind = runner::classify(error);
            let behind = kind["isNonFastForward"] == true;
            if error["name"] != "GitError"
                || kind["isAuthFailure"] == true
                || !(behind
                    || kind["isNetworkFailure"] == true
                    || kind["isRemoteUnreachable"] == true)
            {
                return Err(e);
            }
            cause = error.clone();
            if attempt == attempts {
                break;
            }
            let delay = runner::jitter(attempt as f64, base, cap, rand::random());
            self.callback(json!({"method":"retry","attempt":attempt,"error":error,"delay":delay}))
                .await?;
            if behind {
                let target = format!("refs/remotes/{remote}/{branch}");
                self.run(
                    &self.dir,
                    &[
                        "fetch",
                        "--quiet",
                        "--prune",
                        remote,
                        &format!("+refs/heads/{branch}:{target}"),
                    ],
                )
                .await?;
                if preserve {
                    self.merge(
                        tree,
                        &target,
                        &json!({"message":format!("komnet: reconcile {branch}")}),
                    )
                    .await?;
                } else {
                    self.rebase(tree, &format!("{remote}/{branch}")).await?;
                }
                rebased = true;
            }
        }
        Err(
            CallbackError(json!({"name":"PushExhaustedError","attempts":attempts,"cause":cause}))
                .into(),
        )
    }

    async fn execute(&self, method: &str, args: &[V]) -> Result<V> {
        let arg = |i: usize| args.get(i).unwrap_or(&V::Null);
        let (a, b, c) = (arg(0), arg(1), arg(2));
        let (x, y, z) = (s(a), s(b), s(c));
        let dir = &self.dir;
        match method {
            "lsRemote" | "lsRemoteRooms" | "lsRemoteHeads" => {
                return self.heads(method, x, b).await;
            }
            "resolveRef" | "refExists" => {
                let sha = self
                    .optional(dir, &["rev-parse", "--verify", &format!("{x}^{{commit}}")])
                    .await?;
                return Ok(if method == "refExists" {
                    json!(sha.is_some())
                } else {
                    json!(sha)
                });
            }
            "initBare" => {
                fs::create_dir_all(dir)?;
                self.run(dir, &["init", "--bare", "--initial-branch=main"])
                    .await?;
            }
            "cloneBare" => {
                let destination = std::path::absolute(dir)?;
                let parent = destination.parent().context("missing clone parent")?;
                fs::create_dir_all(parent)?;
                let parent = parent.to_str().context("invalid clone parent")?;
                let dest = destination.to_str().context("invalid clone destination")?;
                if let Err(e) = self
                    .run(
                        parent,
                        &["clone", "--bare", "--filter=blob:none", "--", x, dest],
                    )
                    .await
                {
                    let err = error_info(&e);
                    let detail = s(&err["stderr"]).to_ascii_lowercase();
                    if err["name"] != "GitError"
                        || !["filter", "unrecognized", "not support"]
                            .iter()
                            .any(|term| detail.contains(term))
                    {
                        return Err(e);
                    }
                    // Git removes its own failed clone. Never remove an existing destination.
                    self.run(parent, &["clone", "--bare", "--", x, dest])
                        .await?;
                }
            }
            "setFetchScope" => {
                let key = format!("remote.{x}.fetch");
                let refs = strings(b).map(wire::room_ref).collect::<Result<Vec<_>>>()?;
                let _ = self.run(dir, &["config", "--unset-all", &key]).await;
                for name in std::iter::once("main").chain(refs.iter().map(String::as_str)) {
                    self.run(
                        dir,
                        &[
                            "config",
                            "--add",
                            &key,
                            &format!("+refs/heads/{name}:refs/remotes/{x}/{name}"),
                        ],
                    )
                    .await?;
                }
            }
            "addWorktree" | "addOrphanWorktree" => {
                let parent = Path::new(x).parent().context("missing worktree parent")?;
                fs::create_dir_all(parent)?;
                let mut argv = vec!["worktree", "add"];
                if method == "addOrphanWorktree" {
                    argv.extend(["--orphan", "-b", y, x]);
                } else if let Some(reference) = c["createFrom"].as_str() {
                    argv.extend(["-b", y, x, reference]);
                } else {
                    argv.extend([x, y]);
                }
                self.run(dir, &argv).await?;
            }
            "fastForward" => return self.sync(x, y, false).await,
            "syncPreservingMerges" => {
                self.sync(x, y, true).await?;
            }
            "version" => {
                let raw = self.text(dir, &["--version"]).await?;
                let mut numbers = raw
                    .split(|c: char| !c.is_ascii_digit())
                    .filter_map(|s| s.parse::<u64>().ok());
                return Ok(
                    json!({"raw":raw,"major":numbers.next().unwrap_or_default(),"minor":numbers.next().unwrap_or_default()}),
                );
            }
            "removeWorktree" => {
                let mut argv = vec!["worktree", "remove"];
                if b == true {
                    argv.push("--force");
                }
                argv.push(x);
                self.run(dir, &argv).await?;
            }
            "diff" | "addedSince" => return self.diff(a, y, c, method == "addedSince").await,
            "logAddedPaths" => return self.log(x, y, c).await,
            "readFile" => {
                return Ok(json!(
                    self.optional(dir, &["show", &format!("{x}:{y}")]).await?
                ));
            }
            "commitFile" => return self.commit_file(x, y, z, s(arg(3))).await,
            "discardPath" => self.discard(x, y).await?,
            "head" => return Ok(json!(self.text(x, &["rev-parse", "HEAD"]).await?)),
            "worktreeState" => {
                let (dirty, detached) = self.state(x).await?;
                return Ok(json!({"dirty":dirty,"detached":detached}));
            }
            "restoreClean" => {
                let (mut dirty, detached) = self.state(x).await?;
                if !dirty.is_empty() || detached {
                    self.reset(x, "HEAD").await?;
                    if detached {
                        dirty.push("(interrupted rebase)".to_owned());
                    }
                }
                return Ok(json!(dirty));
            }
            "rollbackTo" => self.reset(x, y).await?,
            "merge" => self.merge(x, y, c).await?,
            "removePaths" => {
                return Ok(json!(
                    self.remove(x, &strings(b).collect::<Vec<_>>()).await?
                ));
            }
            "isDirty" => {
                return Ok(json!(
                    !self.text(x, &["status", "--porcelain"]).await?.is_empty()
                ));
            }
            "commitAll" => {
                self.run(x, &["add", "-A"]).await?;
                if !self
                    .text(x, &["diff", "--cached", "--name-only"])
                    .await?
                    .is_empty()
                {
                    self.command(x, &["commit", "--quiet", "-F", "-"], Some(y))
                        .await?;
                    return Ok(json!(self.text(x, &["rev-parse", "HEAD"]).await?));
                }
            }
            "fetch" => {
                let mut argv = vec!["fetch", "--quiet", "--prune", x];
                argv.extend(strings(b));
                self.run(dir, &argv).await?;
            }
            "pushWithRetry" | "pushPreservingMerges" => {
                return self.push(x, y, c, method == "pushPreservingMerges").await;
            }
            "pushCompareAndSwap" => {
                let remote = c.as_str().unwrap_or("origin");
                return match self
                    .run(x, &["push", "--quiet", remote, &format!("{y}:{y}")])
                    .await
                {
                    Ok(_) => Ok(json!(true)),
                    Err(e) if runner::classify(error_info(&e))["isNonFastForward"] == true => {
                        Ok(json!(false))
                    }
                    Err(e) => Err(e),
                };
            }
            "aheadCount" => {
                let ahead = self
                    .optional(x, &["rev-list", "--count", &format!("{y}..HEAD")])
                    .await?;
                let count = match ahead {
                    Some(n) => n,
                    None => self
                        .optional(x, &["rev-list", "--count", "HEAD"])
                        .await?
                        .unwrap_or_else(|| "0".into()),
                };
                return Ok(json!(count.parse::<u64>()?));
            }
            "hasCommonAncestor" => {
                return Ok(json!(
                    self.optional(dir, &["merge-base", x, y]).await?.is_some()
                ));
            }
            "isAncestor" => return Ok(json!(self.ancestor(x, y).await?)),
            "pushNewBranch" => {
                let remote = c.as_str().unwrap_or("origin");
                self.run(
                    x,
                    &[
                        "push",
                        "--quiet",
                        "--set-upstream",
                        remote,
                        &format!("{y}:{y}"),
                    ],
                )
                .await?;
            }
            _ => bail!("unknown repo method {method}"),
        }
        Ok(V::Null)
    }
}
