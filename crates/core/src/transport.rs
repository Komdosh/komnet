use super::*;
use rand::Rng;
use std::io::{ErrorKind, Read};
#[cfg(unix)]
use std::os::unix::{fs::MetadataExt, process::CommandExt};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub fn host() -> String {
    hostname::get()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn boot_ms() -> i64 {
    #[cfg(target_os = "macos")]
    {
        let mut t = libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        };
        let mut len = std::mem::size_of_val(&t);
        // SAFETY: the kernel receives a writable timeval and its exact buffer length.
        if unsafe {
            libc::sysctlbyname(
                c"kern.boottime".as_ptr(),
                (&mut t as *mut libc::timeval).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } == 0
        {
            return t.tv_sec * 1000;
        }
    }
    #[cfg(target_os = "linux")]
    if let Ok(stat) = fs::read_to_string("/proc/stat")
        && let Some(boot) = stat
            .lines()
            .find_map(|l| l.strip_prefix("btime ")?.parse::<i64>().ok())
    {
        return boot * 1000;
    }
    #[cfg(windows)]
    {
        // SAFETY: reads the monotonic uptime and takes no pointers.
        Utc::now().timestamp_millis()
            - unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } as i64
    }
    #[cfg(unix)]
    0
}

#[cfg(unix)]
pub fn process_alive(pid: i32) -> bool {
    // SAFETY: positive pid and signal 0 query existence without delivering a signal.
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH))
}
#[cfg(windows)]
use crate::windows::file_id;
#[cfg(windows)]
pub use crate::windows::process_alive;

#[cfg(unix)]
fn file_id(file: &fs::File) -> std::io::Result<(u64, u64)> {
    let m = file.metadata()?;
    Ok((m.dev(), m.ino()))
}
fn same_file(path: &Path, id: (u64, u64)) -> bool {
    #[cfg(unix)]
    {
        fs::symlink_metadata(path).is_ok_and(|m| (m.dev(), m.ino()) == id)
    }
    #[cfg(windows)]
    {
        fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
            && fs::File::open(path)
                .and_then(|f| file_id(&f))
                .is_ok_and(|cur| cur == id)
    }
}

pub struct Lock(PathBuf, (u64, u64));
impl Lock {
    pub fn inspect(path: &Path) -> Result<V> {
        Self::inspect_at(path, boot_ms())
    }
    fn inspect_at(path: &Path, boot: i64) -> Result<V> {
        Self::inspect_with(path, boot, 300_000)
    }
    fn inspect_with(path: &Path, boot: i64, stale_ms: i64) -> Result<V> {
        let md = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(V::Null),
            Err(e) => return Err(e.into()),
        };
        ensure!(md.is_file(), "invalid lock path {}", path.display());
        let record: V = fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(V::Null);
        let acquired = millis(s(&record["acquiredAt"]));
        let pid = record["pid"]
            .as_i64()
            .and_then(|x| i32::try_from(x).ok())
            .filter(|x| *x > 0);
        let (Some(at), Some(pid), Some(owner)) = (acquired, pid, record["host"].as_str()) else {
            return Ok(
                json!({"pid":0,"host":"unknown","acquiredAt":"unknown","ageMs":0,"alive":null,"stale":md.modified()?.elapsed().unwrap_or_default()>Duration::from_secs(10)}),
            );
        };
        let age = (Utc::now().timestamp_millis() - at).max(0);
        let local = owner == host();
        let alive = local.then(|| process_alive(pid));
        let stale = match alive {
            Some(live) => !live || at < boot - 60000,
            None => age > stale_ms,
        };
        Ok(
            json!({"pid":pid,"host":owner,"acquiredAt":record["acquiredAt"],"ageMs":age,"alive":alive,"stale":stale}),
        )
    }
    pub fn acquire(path: &Path) -> Result<Self> {
        Self::acquire_with(path, &V::Null)
    }
    pub(crate) fn inspect_for(path: &Path, stale_ms: i64) -> Result<V> {
        Self::inspect_with(path, boot_ms(), stale_ms)
    }
    pub(crate) fn acquire_with(path: &Path, options: &V) -> Result<Self> {
        let timeout = options["timeoutMs"].as_u64().unwrap_or(30_000);
        let poll = options["pollMs"].as_u64().unwrap_or(100);
        let stale_ms = options["staleMs"].as_i64().unwrap_or(300_000);
        let dir = path.parent().context("missing lock parent")?;
        fs::create_dir_all(dir)?;
        let start = Instant::now();
        loop {
            match fs::File::create_new(path) {
                Ok(mut f) => {
                    let lock = Self(path.to_owned(), file_id(&f)?);
                    serde_json::to_writer(
                        &mut f,
                        &json!({"pid":std::process::id(),"host":host(),"acquiredAt":now()}),
                    )?;
                    return Ok(lock);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.into()),
            }
            let existing = match fs::File::open(path) {
                Ok(f) => f,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let holder = Self::inspect_for(path, stale_ms)?;
            if holder["stale"] == true
                && existing.try_lock().is_ok()
                && same_file(path, file_id(&existing)?)
            {
                match fs::remove_file(path) {
                    Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                    _ => continue,
                }
            }
            ensure!(
                start.elapsed() < Duration::from_millis(timeout),
                "timed out after {timeout}ms waiting for {} (held by pid {} on {})",
                path.display(),
                holder["pid"],
                s(&holder["host"])
            );
            thread::sleep(Duration::from_millis(poll));
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        if same_file(&self.0, self.1) {
            let _ = fs::remove_file(&self.0);
        }
    }
}

pub fn first_meaningful_line(detail: &str) -> Option<&str> {
    detail
        .lines()
        .find(|line| !line.trim().is_empty() && !line.starts_with("fatal: Could not read"))
}
pub fn concise(raw: &str) -> String {
    let detail = raw
        .split_once("failed (")
        .and_then(|(_, tail)| tail.split_once("): "))
        .map_or(raw, |(_, detail)| detail);
    let text = first_meaningful_line(detail).unwrap_or(detail).trim();
    if text.chars().count() > 200 {
        format!("{}…", text.chars().take(199).collect::<String>())
    } else {
        text.to_owned()
    }
}
pub fn git_path() -> Result<&'static str> {
    static BIN: OnceLock<String> = OnceLock::new();
    if let Some(path) = BIN.get() {
        return Ok(path);
    }
    let candidates = git_candidates(env::var("KOMNET_GIT").unwrap_or_default());
    let path = resolve_git(&candidates, &env::var("PATH").unwrap_or_default())?;
    Ok(BIN.get_or_init(|| path.to_owned()))
}

#[cfg(windows)]
pub(crate) fn git_candidates(configured: String) -> Vec<String> {
    let mut paths = vec![configured, "git.exe".into()];
    for (key, suffix) in [
        ("ProgramFiles", r"Git\cmd\git.exe"),
        ("LOCALAPPDATA", r"Programs\Git\cmd\git.exe"),
    ] {
        if let Some(base) = env::var_os(key) {
            paths.push(
                PathBuf::from(base)
                    .join(suffix)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    paths
}

#[cfg(unix)]
pub(crate) fn git_candidates(configured: String) -> [String; 6] {
    [
        configured,
        "git".into(),
        "/usr/bin/git".into(),
        "/opt/homebrew/bin/git".into(),
        "/usr/local/bin/git".into(),
        "/bin/git".into(),
    ]
}

pub(crate) fn resolve_git<'a>(candidates: &'a [String], search_path: &str) -> Result<&'a str> {
    for path in candidates.iter().filter(|path| !path.is_empty()) {
        if Command::new(path)
            .arg("--version")
            .env("PATH", search_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Ok(path);
        }
    }
    let tried: Vec<_> = candidates
        .iter()
        .filter(|p| !p.is_empty())
        .map(String::as_str)
        .collect();
    let search_path = if search_path.is_empty() {
        "(empty)"
    } else {
        search_path
    };
    Err(Failure(
        "GIT_NOT_FOUND",
        format!(
            "git not found — tried {}. Check the inherited PATH={search_path}. Set KOMNET_GIT=/full/path/to/git, then run komnet doctor.",
            tried.join(", ")
        ),
    )
    .into())
}

#[cfg(all(test, unix))]
#[path = "git_discovery_cases.rs"]
mod git_discovery_cases;

fn drain(
    mut pipe: impl Read + Send + 'static,
    eof: std::sync::mpsc::Sender<()>,
) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut bytes = vec![];
        let count = pipe.read_to_end(&mut bytes);
        let _ = eof.send(());
        count?;
        Ok(bytes)
    })
}
// The public library accepts an asynchronous GitRunner per Network. Each
// blocking operation owns its callback, including on pooled worker threads.
pub(crate) type GitCallback = Box<dyn Fn(&Path, &[&str], u64, &V) -> Result<String> + Send>;
thread_local! {
    static RUNNER: std::cell::RefCell<Option<GitCallback>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn take_git_runner() -> Option<GitCallback> {
    RUNNER.take()
}

pub fn with_git_runner<T>(runner: GitCallback, perform: impl FnOnce() -> T) -> T {
    struct Restore(Option<GitCallback>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RUNNER.replace(self.0.take());
        }
    }
    let _scope = Restore(RUNNER.replace(Some(runner)));
    perform()
}

fn run(cwd: &Path, args: &[&str], operation: &V) -> Result<String> {
    let timeout = if matches!(
        args.first(),
        Some(&"fetch" | &"push" | &"clone" | &"ls-remote")
    ) {
        120
    } else {
        30
    };
    if let Some(result) = RUNNER.with_borrow(|runner| {
        runner
            .as_ref()
            .map(|callback| callback(cwd, args, timeout * 1000, operation))
    }) {
        return result;
    }
    execute(
        git_path()?,
        cwd,
        args,
        Duration::from_secs(timeout),
        Duration::from_secs(5),
    )
}
fn execute(
    program: &str,
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
    grace: Duration,
) -> Result<String> {
    let Capture {
        stdout,
        stderr,
        status,
        interrupted,
    } = GitProcess {
        program,
        cwd,
        args,
        timeout,
        grace,
        options: &V::Null,
        cancel: None,
    }
    .run()?;
    ensure!(
        !interrupted,
        "git {} timed out after {}ms",
        args.first().unwrap_or(&""),
        timeout.as_millis()
    );
    ensure!(
        status.success(),
        "git {} failed ({}): {}",
        args.first().unwrap_or(&""),
        status.code().unwrap_or(-1),
        if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        }
    );
    Ok(stdout)
}
pub(crate) const GLOBAL_FLAGS: &[&str] = &[
    "-c",
    "protocol.version=2",
    "-c",
    "core.quotePath=false",
    "-c",
    "advice.detachedHead=false",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "tag.gpgsign=false",
    #[cfg(windows)]
    "-c",
    #[cfg(windows)]
    "core.autocrlf=false",
    #[cfg(windows)]
    "-c",
    #[cfg(windows)]
    "core.longpaths=true",
];

pub(crate) struct GitProcess<'a> {
    pub program: &'a str,
    pub cwd: &'a Path,
    pub args: &'a [&'a str],
    pub timeout: Duration,
    pub grace: Duration,
    pub options: &'a V,
    pub cancel: Option<&'a std::sync::atomic::AtomicBool>,
}
pub(crate) struct Capture {
    pub stdout: String,
    pub stderr: String,
    pub status: std::process::ExitStatus,
    pub interrupted: bool,
}
impl GitProcess<'_> {
    pub fn run(&self) -> Result<Capture> {
        let mut cmd = Command::new(self.program);
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        crate::windows::background(&mut cmd);
        cmd.current_dir(self.cwd)
            .args(GLOBAL_FLAGS)
            .args(self.args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env(
                "GIT_ASKPASS",
                env::var_os("GIT_ASKPASS").unwrap_or_default(),
            )
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C")
            .env("LANG", "C");
        if let Some(extra) = self.options["env"].as_object() {
            for (name, value) in extra {
                cmd.env(name, s(value));
            }
        }
        let input = self.options["input"].as_str();
        let mut child = cmd
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        #[cfg(windows)]
        let job = crate::windows::Job::attach(&child);
        // A short Git command normally closes both pipes on exit. Wake the
        // waiter promptly, but still poll cancellation when a child is silent.
        // Keep one sender here for children that close both pipes before exiting.
        let (eof, events) = std::sync::mpsc::channel();
        let out = drain(child.stdout.take().unwrap(), eof.clone());
        let err = drain(child.stderr.take().unwrap(), eof.clone());
        // Write independently so a reader that stalls on stdin remains cancellable.
        let writer = child.stdin.take().map(|mut pipe| {
            let text = input.unwrap_or_default().to_owned();
            thread::spawn(move || pipe.write_all(text.as_bytes()))
        });
        let start = Instant::now();
        let mut term: Option<Instant> = None;
        let mut killed = false;
        let mut delay = 1;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let stop = self
                .cancel
                .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire));
            let signal = match term {
                None if stop || start.elapsed() >= self.timeout => {
                    term = Some(Instant::now());
                    Some(false)
                }
                Some(at) if !killed && at.elapsed() >= self.grace => {
                    killed = true;
                    Some(true)
                }
                _ => None,
            };
            if let Some(force) = signal {
                #[cfg(windows)]
                crate::windows::stop(&mut child, job.as_ref(), force);
                #[cfg(unix)]
                let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
                #[cfg(unix)]
                // SAFETY: this is our unreaped child in its own new process group.
                unsafe {
                    libc::kill(-(child.id() as i32), sig);
                }
            }
            if events.recv_timeout(Duration::from_millis(delay)).is_ok() {
                delay = 1;
            } else {
                delay = (delay * 2).min(20);
            }
        };
        if let Some(writer) = writer {
            let sent = writer.join().map_err(|_| anyhow!("stdin interrupted"))?;
            if status.success() {
                sent?;
            }
        }
        let stdout =
            String::from_utf8_lossy(&out.join().map_err(|_| anyhow!("stdout interrupted"))??)
                .into_owned();
        let stderr =
            String::from_utf8_lossy(&err.join().map_err(|_| anyhow!("stderr interrupted"))??)
                .into_owned();
        Ok(Capture {
            status,
            stdout,
            stderr,
            interrupted: term.is_some(),
        })
    }
}
pub fn raw(cwd: &Path, args: &[&str]) -> Result<String> {
    repo_step(cwd, args, &V::Null)
}

// Supply the equivalent public Repo method to embedders. The native command
// remains the single source of the actual worktree, refspec and retry policy.
pub(crate) fn repo_step(cwd: &Path, args: &[&str], operation: &V) -> Result<String> {
    let e = match run(cwd, args, operation) {
        Ok(x) => return Ok(x),
        Err(e) => e,
    };
    if let Some(path) = remove_stale_lock(cwd, &e.to_string(), 600_000)? {
        eprintln!("removed stale git lock {}", path.display());
        return run(cwd, args, operation);
    }
    Err(e)
}
pub(crate) fn remove_stale_lock(cwd: &Path, text: &str, stale_ms: u64) -> Result<Option<PathBuf>> {
    if let Some((_, tail)) = text.split_once("Unable to create '")
        && let Some((lock, _)) = tail.split_once(".lock': File exists")
    {
        let p = cwd.join(format!("{lock}.lock"));
        let base = if cwd.join("HEAD").is_file() && cwd.join("objects").is_dir() {
            cwd.to_owned()
        } else if cwd.join(".git").is_dir() && !cwd.join(".git").is_symlink() {
            cwd.join(".git")
        } else {
            let dot = fs::read_to_string(cwd.join(".git")).unwrap_or_default();
            PathBuf::from(dot.trim().strip_prefix("gitdir: ").unwrap_or(""))
                .ancestors()
                .nth(2)
                .unwrap_or(Path::new(""))
                .to_owned()
        };
        if base.is_absolute()
            && base
                .canonicalize()
                .is_ok_and(|root| p.canonicalize().is_ok_and(|path| path.starts_with(&root)))
            && !p
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            && fs::symlink_metadata(&p).is_ok_and(|m| {
                m.is_file()
                    && m.modified()
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|a| a.as_millis() >= u128::from(stale_ms))
            })
        {
            fs::remove_file(&p)?;
            return Ok(Some(p));
        }
    }
    Ok(None)
}
pub fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    Ok(raw(cwd, args)?.trim().to_owned())
}
// Protocol paths and Git pathspecs are always slash-separated, even when
// the directory traversal came from Windows std::fs.
pub(crate) fn git_relative<'a>(
    tree: &Path,
    file: &'a Path,
) -> Result<Option<std::borrow::Cow<'a, str>>> {
    Ok(file.strip_prefix(tree)?.to_str().map(|rel| {
        #[cfg(windows)]
        {
            std::borrow::Cow::Owned(rel.replace('\\', "/"))
        }
        #[cfg(unix)]
        {
            std::borrow::Cow::Borrowed(rel)
        }
    }))
}

pub fn checked_path(tree: &Path, rel: &str) -> Result<PathBuf> {
    let mut p = tree.to_owned();
    ensure!(tree.join(".git").is_file(), "missing transport worktree");
    for part in Path::new(rel).components() {
        let std::path::Component::Normal(x) = part else {
            bail!("invalid transport path")
        };
        p.push(x);
        ensure!(!p.is_symlink(), "unexpected symlink in transport");
    }
    Ok(p)
}
pub fn commit(tree: &Path, path: &str, data: &str, subject: &str, create: bool) -> Result<String> {
    commit_file(tree, path, data, subject, create)?;
    git(tree, &["rev-parse", "HEAD"])
}

pub(crate) fn commit_file(
    tree: &Path,
    path: &str,
    data: &str,
    subject: &str,
    create: bool,
) -> Result<()> {
    let p = checked_path(tree, path)?;
    if create {
        fs::create_dir_all(p.parent().unwrap())?;
        let mut file = fs::File::create_new(&p)?;
        if let Err(e) = file.write_all(data.as_bytes()) {
            let _ = fs::remove_file(&p);
            return Err(e.into());
        }
    } else {
        atomic(&p, data.as_bytes())?;
    }
    let result = git(tree, &["add", "--", path])
        .and_then(|_| git(tree, &["commit", "--quiet", "-m", subject, "--", path]));
    if let Err(e) = result {
        if git(tree, &["rev-parse", "--verify", &format!("HEAD:{path}")]).is_ok() {
            git(tree, &["checkout", "HEAD", "--", path])?;
        } else {
            let _ = git(
                tree,
                &["rm", "--cached", "--quiet", "--ignore-unmatch", "--", path],
            );
            fs::remove_file(&p)?;
        }
        return Err(e);
    }
    Ok(())
}
pub fn fetch(store: &Path, branch: &str) -> Result<()> {
    fetch_for_repo(store, &[branch], None)
}

pub(crate) fn fetch_for_repo(store: &Path, branches: &[&str], remote: Option<&str>) -> Result<()> {
    let specs: Vec<_> = branches
        .iter()
        .map(|branch| format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"))
        .collect();
    let operation = remote
        .map(|remote| json!({"method":"fetch","args":[remote,specs]}))
        .unwrap_or_default();
    let mut args = vec!["fetch", "--quiet", "--no-tags"];
    if specs.len() > 1 {
        args.push("--atomic");
    }
    args.push("origin");
    args.extend(specs.iter().map(String::as_str));
    repo_step(store, &args, &operation)?;
    Ok(())
}
pub fn refresh(tree: &Path, branch: &str) -> Result<()> {
    let target = format!("refs/remotes/origin/{branch}");
    if git(tree, &["merge-base", "--is-ancestor", &target, "HEAD"]).is_ok() {
        return Ok(());
    }
    if git(tree, &["merge", "--quiet", "--ff-only", &target]).is_ok() {
        return Ok(());
    }
    // A v2 record outbox may already contain the complete, compact seal
    // followed by local profile writes. Rebasing it drops the source merge.
    if branch == "main"
        && !git(
            tree,
            &[
                "rev-list",
                "--merges",
                "--max-count=1",
                &format!("{target}..HEAD"),
            ],
        )?
        .is_empty()
    {
        ensure_compact_record(tree)?;
        if let Err(e) = git(tree, &["merge", "--quiet", "--no-edit", &target]) {
            let _ = git(tree, &["merge", "--abort"]);
            return Err(e);
        }
    } else if let Err(e) = git(tree, &["rebase", &target]) {
        let _ = git(tree, &["rebase", "--abort"]);
        return Err(e);
    }
    Ok(())
}
pub fn backoff(attempt: u32, base: u64, cap: u64) -> u64 {
    let ceiling = base
        .saturating_mul(1u64 << attempt.saturating_sub(1).min(63))
        .min(cap);
    rand::rng().random_range(0..ceiling.max(1))
}
pub fn non_ff(msg: &str) -> bool {
    msg.contains("non-fast-forward")
        || msg.contains("fetch first")
        || msg.contains("cannot lock ref") && msg.contains("but expected")
}
pub fn offline(msg: &str) -> bool {
    let m = msg.to_lowercase();
    ![
        "permission denied",
        "authentication failed",
        "could not read username",
        "access denied",
    ]
    .iter()
    .any(|x| m.contains(x))
        && [
            "could not resolve host",
            "connection timed out",
            "connection refused",
            "network is unreachable",
            "early eof",
            "rpc failed",
            "could not read from remote repository",
            "does not appear to be a git repository",
            "repository not found",
            "no such file or directory",
            "no such host",
        ]
        .iter()
        .any(|x| m.contains(x))
}
// Direct record writers can run before the first sync of an upgraded
// home. Never publish an interrupted v2 room merge from that route either.
fn ensure_compact_record(tree: &Path) -> Result<()> {
    let paths = git(
        tree,
        &[
            "ls-tree",
            "-r",
            "--name-only",
            "refs/heads/main",
            "--",
            "rooms/",
        ],
    )?;
    ensure!(
        !paths.lines().any(|p| wire::is_message_path(p)
            || p.ends_with("/.seal/lock.json")
            || p.ends_with("/.seal/transaction.json")),
        "interrupted room seal on main requires sync before publishing"
    );
    Ok(())
}

pub fn push(tree: &Path, branch: &str, attempts: u32) -> Result<u32> {
    if branch == "main" {
        ensure_compact_record(tree)?;
    }
    for i in 1..=attempts {
        let Err(e) = git(
            tree,
            &["push", "--quiet", "origin", &format!("{branch}:{branch}")],
        ) else {
            return Ok(i);
        };
        let msg = e.to_string();
        if i == attempts || !(non_ff(&msg) || offline(&msg)) {
            return Err(e);
        }
        thread::sleep(Duration::from_millis(backoff(
            i,
            if attempts <= 3 { 100 } else { 200 },
            if attempts <= 3 { 1000 } else { 15000 },
        )));
        if non_ff(&msg) {
            fetch(tree, branch)?;
            refresh(tree, branch)?;
        }
    }
    bail!("no push attempts")
}

#[cfg(all(test, unix))]
#[path = "transport_cases.rs"]
mod transport_cases;
