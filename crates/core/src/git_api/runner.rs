use super::*;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::sync::atomic::{AtomicBool, Ordering};
use transport::{GLOBAL_FLAGS, GitProcess};

type Jobs = BTreeMap<String, Arc<AtomicBool>>;
static RUNNING: LazyLock<Mutex<Jobs>> = LazyLock::new(Mutex::default);

pub(super) fn classify(error: &V) -> V {
    let raw = s(&error["stderr"]).to_ascii_lowercase();
    let matches = |terms: &[&str]| terms.iter().any(|term| raw.contains(term));
    static REJECTION: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\b(non-fast-forward|fetch first)\b").unwrap());
    json!({
        "isNonFastForward":REJECTION.is_match(&raw),
        "isAuthFailure":matches(&["permission denied","authentication failed","could not read username","access denied"]),
        "isNetworkFailure":matches(&["could not resolve host","connection timed out","connection refused","network is unreachable","early eof","rpc failed"]),
        "isRemoteUnreachable":matches(&["could not read from remote repository","does not appear to be a git repository","repository not found","no such file or directory","no such host"]),
    })
}

pub(super) fn jitter(attempt: f64, base: f64, cap: f64, rand: f64) -> f64 {
    (rand * (base * 2f64.powf(attempt - 1.0)).min(cap)).floor()
}

fn run(binary: &str, argv: &V, opts: &V, runner: &V) -> Result<V> {
    let id = s(&runner["job"]);
    let cancel = RUNNING
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .context("missing GitRunner job")?;
    let cwd = Path::new(opts["cwd"].as_str().context("missing GitRunner cwd")?);
    let args: Vec<_> = strings(argv).collect();
    ensure!(
        argv.is_array() && args.len() == arr(argv).len(),
        "git arguments must be strings"
    );
    let cmd = GitProcess {
        program: binary,
        cwd,
        args: &args,
        timeout: Duration::from_millis(opts["timeoutMs"].as_u64().unwrap_or(30_000)),
        grace: Duration::from_millis(runner["killGraceMs"].as_u64().unwrap_or(5_000)),
        options: opts,
        cancel: Some(&cancel),
    };
    let stale = runner["staleLockMs"].as_u64().unwrap_or(600_000);
    let mut log = None;
    loop {
        let (stdout, stderr, code, signal) = match cmd.run() {
            Ok(capture) if capture.status.success() => {
                return Ok(json!({
                    "value":{"stdout":capture.stdout,"stderr":capture.stderr},"log":log
                }));
            }
            Ok(capture) => (
                capture.stdout,
                capture.stderr,
                capture.status.code(),
                #[cfg(unix)]
                capture.status.signal(),
                #[cfg(windows)]
                None::<&str>,
            ),
            Err(e) => (String::new(), e.to_string(), None, None),
        };
        if log.is_none()
            && !cancel.load(Ordering::Acquire)
            && !RUNNING.lock().unwrap().keys().any(|other| other != id)
            && let Some(path) = transport::remove_stale_lock(cwd, &stderr, stale)?
        {
            log = Some(format!("removed stale git lock {}", path.display()));
            continue;
        }
        #[cfg(unix)]
        let signal = signal.map(|signal| match signal {
            libc::SIGTERM => "SIGTERM",
            libc::SIGKILL => "SIGKILL",
            libc::SIGINT => "SIGINT",
            libc::SIGPIPE => "SIGPIPE",
            libc::SIGABRT => "SIGABRT",
            libc::SIGHUP => "SIGHUP",
            libc::SIGSEGV => "SIGSEGV",
            _ => "SIGUNKNOWN",
        });
        let mut full = GLOBAL_FLAGS.to_vec();
        full.extend(&args);
        return Ok(
            json!({"error":{"args":full,"exitCode":code,"signal":signal,"stdout":stdout,"stderr":stderr,"cwd":cwd},"log":log}),
        );
    }
}

fn locks(root: &Path, options: &V) -> Result<V> {
    let clock = options["now"]
        .as_i64()
        .unwrap_or_else(|| Utc::now().timestamp_millis());
    let threshold = options["staleMs"].as_i64().unwrap_or(600_000);
    let mut dirs = vec![(root.to_owned(), false), (root.join("refs"), true)];
    if !root.join("worktrees").is_symlink() {
        dirs.extend(
            entries(&root.join("worktrees"))
                .unwrap_or_default()
                .into_iter()
                .map(|p| (p, false)),
        );
    }
    let mut locks = Vec::new();
    while let Some((dir, recurse)) = dirs.pop() {
        if dir.is_symlink() {
            continue;
        }
        for path in entries(&dir).unwrap_or_default() {
            if recurse && path.is_dir() {
                dirs.push((path, true));
            } else if path.extension().is_some_and(|x| x == "lock")
                && let Ok(meta) = fs::symlink_metadata(&path)
                && meta.is_file()
                && let Ok(modified) = meta.modified()
            {
                let age = clock
                    .saturating_sub(chrono::DateTime::<Utc>::from(modified).timestamp_millis())
                    .max(0);
                locks.push(
                    json!({"path":path,"bytes":meta.len(),"ageMs":age,"stale":age>=threshold}),
                );
            }
        }
    }
    locks.sort_by(|a, b| s(&a["path"]).cmp(s(&b["path"])));
    Ok(V::Array(locks))
}

pub(super) fn invoke(name: &str, args: &[V]) -> Result<V> {
    let arg = |i: usize| args.get(i).unwrap_or(&V::Null);
    match name {
        "git.runner.resolve" => {
            let mut candidates =
                transport::git_candidates(env::var("KOMNET_GIT").unwrap_or_default());
            candidates[1] = arg(0).as_str().unwrap_or("git").to_owned();
            Ok(json!(transport::resolve_git(
                &candidates,
                &env::var("PATH").unwrap_or_default()
            )?))
        }
        "git.runner.begin" => {
            let id = wire::ulid();
            RUNNING
                .lock()
                .unwrap()
                .insert(id.clone(), Arc::new(AtomicBool::new(false)));
            Ok(json!(id))
        }
        "git.runner.end" => {
            RUNNING.lock().unwrap().remove(s(arg(0)));
            Ok(V::Null)
        }
        "git.runner.terminate" => {
            let jobs = RUNNING.lock().unwrap();
            for id in strings(arg(0)) {
                if let Some(flag) = jobs.get(id) {
                    flag.store(true, Ordering::Release)
                }
            }
            Ok(V::Null)
        }
        "git.runner.run" => run(s(arg(0)), arg(1), arg(2), arg(3)),
        "git.runner.text" => Ok(json!(s(arg(0)).trim())),
        "git.runner.lines" => Ok(json!(
            s(arg(0))
                .split('\n')
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
        )),
        "git.classify" => Ok(classify(arg(0))),
        "git.locks" => locks(Path::new(s(arg(0))), arg(1)),
        "git.backoff" => Ok(json!(jitter(
            arg(0).as_f64().unwrap_or(1.0),
            arg(1).as_f64().unwrap_or(0.0),
            arg(2).as_f64().unwrap_or(0.0),
            arg(3).as_f64().unwrap_or_else(rand::random)
        ))),
        _ => bail!("unknown git API method {name}"),
    }
}
