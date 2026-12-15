//! Local filesystem adapter for the human-started relay. Announcements carry
//! metadata. A reply body is returned only by an explicit read operation.
use super::*;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc,
    time::{Duration, Instant},
};
use watch::{Seen, field};
type Flags<'a> = HashMap<&'a str, &'a str>;

pub fn run(args: &[String]) -> Result<i32> {
    let home = komnet_core::home();
    let root = home.join("gateway");
    let mut args = args.iter().map(String::as_str);
    let cmd = args.next().unwrap_or_default();
    let allowed: &[&str] = match cmd {
        "queue-request" => &["--room", "--body", "--project-dir", "--session"],
        "replies" => &["--read", "--list", "--mark-delivered", "--project-dir"],
        "await-reply" => &["--timeout", "--expect", "--key"],
        "watch-inbox" => &[],
        _ => usage!("komnet gateway queue-request | replies | await-reply | watch-inbox"),
    };
    let mut flags = Flags::new();
    while let Some(k) = args.next() {
        ensure!(allowed.contains(&k), "unknown option: {k}");
        let value = if k == "--list" {
            ""
        } else {
            args.next()
                .with_context(|| format!("{k} requires a value"))?
        };
        ensure!(flags.insert(k, value).is_none(), "duplicate option: {k}");
    }
    match cmd {
        "queue-request" => queue(&root, &flags),
        "replies" => replies(&root, &flags),
        "await-reply" => wait(&root, &flags),
        _ => monitor(&home, &root),
    }
}

fn project(flags: &Flags<'_>) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();
    let path = env::current_dir()?.join(flags.get("--project-dir").copied().unwrap_or("."));
    for part in path.components() {
        match part {
            std::path::Component::CurDir => (),
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(part),
        }
    }
    Ok(normalized)
}
// Keep the POSIX cksum keys used by existing relay queues without requiring
// a Unix utility in a Windows editor's PATH.
fn key(path: &Path) -> String {
    fn update(mut crc: u32, byte: u8) -> u32 {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc >> 31 != 0 { 0x04c11db7 } else { 0 };
        }
        crc
    }
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut crc = bytes.iter().copied().fold(0, update);
    let mut len = bytes.len();
    while len > 0 {
        crc = update(crc, len as u8);
        len >>= 8;
    }
    (!crc).to_string()
}

#[test]
fn project_keys_match_posix_cksum() {
    assert_eq!(key(Path::new("123456789")), "930766865");
    assert_eq!(key(Path::new("")), "4294967295");
}
fn safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
}
fn queue(root: &Path, flags: &Flags<'_>) -> Result<i32> {
    let room = flags.get("--room").copied().unwrap_or_default().trim();
    ensure!(
        komnet_protocol::valid_room(room),
        "--room must be a lowercase, dash-separated room id"
    );
    let body = flags.get("--body").copied().unwrap_or_default().trim();
    ensure!(!body.is_empty(), "--body must not be empty");
    let project = project(flags)?;
    let default = format!(
        "codex-{}",
        project.file_name().unwrap_or_default().to_string_lossy()
    );
    let session: String = flags
        .get("--session")
        .copied()
        .unwrap_or(&default)
        .chars()
        .take(60)
        .map(|c| if safe(c) { c } else { '-' })
        .collect();
    let session = if session.is_empty() {
        "codex"
    } else {
        session.as_str()
    };
    let dir = root.join("requests");
    ensure!(
        dir.is_dir(),
        "gateway request directory does not exist: {}",
        dir.display()
    );
    let reply_key = key(&project);
    let time = chrono::Utc::now();
    let stamp = time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut bytes = rand::random::<[u8; 16]>();
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let id = format!("{:032x}", u128::from_be_bytes(bytes));
    let file = format!(
        "{}-{}-{}-{}-{}-{}.json",
        time.format("%Y%m%d%H%M%S%3f"),
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    );
    let payload =
        json!({"session":session,"replyKey":reply_key,"room":room,"body":body,"queuedAt":stamp});
    let mut pending = tempfile::NamedTempFile::new_in(&dir)?;
    writeln!(pending, "{payload:#}")?;
    pending.persist(dir.join(&file))?;
    out!(
        "{}",
        json!({"state":"queued","file":file,"room":room,"replyKey":reply_key,"session":session})
    );
    Ok(0)
}

fn files(dir: &Path, suffix: &str) -> Result<Vec<String>> {
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut names = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        if let Ok(name) = entry.file_name().into_string()
            && name.len() > suffix.len()
            && name.ends_with(suffix)
            && name.chars().all(safe)
        {
            names.push(name)
        }
    }
    names.sort();
    Ok(names)
}
fn metadata(name: &str) -> V {
    let mut fields = name.strip_suffix(".md").unwrap_or(name).split("--");
    let mut next = || fields.next().unwrap_or("-");
    json!({"file":name,"id":next(),"room":next(),"from":next()})
}
fn replies(root: &Path, flags: &Flags<'_>) -> Result<i32> {
    let base = root.join("replies").join(key(&project(flags)?));
    let dir = base.join("pending");
    let actions = flags
        .iter()
        .filter(|(k, _)| **k != "--project-dir")
        .collect::<Vec<_>>();
    ensure!(actions.len() <= 1, "choose exactly one reply operation");
    let (mode, file) = actions.first().map_or(("--list", ""), |(k, v)| (**k, **v));
    if mode == "--list" {
        let list = V::Array(files(&dir, ".md")?.iter().map(|n| metadata(n)).collect());
        out!("{list:#}");
        return Ok(0);
    }
    ensure!(
        file.len() > 3 && file.ends_with(".md") && file.chars().all(safe),
        "reply filename must be a safe .md basename"
    );
    let path = dir.join(file);
    ensure!(
        path.symlink_metadata().is_ok_and(|m| m.is_file()),
        "pending reply does not exist: {file}"
    );
    let mut record = metadata(file);
    if mode == "--read" {
        record["body"] = json!(fs::read_to_string(path)?);
        out!("{record:#}")
    } else {
        let delivered = base.join("delivered");
        fs::create_dir_all(&delivered)?;
        let dest = delivered.join(file);
        ensure!(
            dest.symlink_metadata().is_err(),
            "delivered reply already exists: {file}"
        );
        fs::rename(path, dest)?;
        record["state"] = json!("delivered");
        out!("{record}")
    }
    Ok(0)
}

struct Changes {
    watcher: Option<RecommendedWatcher>,
    receiver: mpsc::Receiver<()>,
    // Keep the receiver connected when no native watcher could be created.
    _sender: mpsc::SyncSender<()>,
}
impl Changes {
    fn open() -> Self {
        let (sender, receiver) = mpsc::sync_channel(1);
        let tx = sender.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !e.kind.is_access()) {
                let _ = tx.try_send(());
            }
        })
        .ok();
        Self {
            watcher,
            receiver,
            _sender: sender,
        }
    }
    fn attach(&mut self, path: &Path) -> bool {
        fs::create_dir_all(path).is_ok()
            && self
                .watcher
                .as_mut()
                .is_some_and(|w| w.watch(path, RecursiveMode::Recursive).is_ok())
    }
    fn wait(&self, delay: Duration) {
        if self.receiver.recv_timeout(delay).is_ok() {
            std::thread::sleep(Duration::from_millis(300));
            let _ = self.receiver.try_recv();
        }
    }
}
fn number(input: Option<&&str>, default: u64, min: u64, max: u64) -> u64 {
    input
        .and_then(|v| v.parse::<i64>().ok())
        .map_or(default, |n| n.max(0) as u64)
        .clamp(min, max)
}
fn wait(root: &Path, flags: &Flags<'_>) -> Result<i32> {
    let key = flags.get("--key").copied().unwrap_or_default();
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_digit()) {
        usage!("komnet gateway await-reply --key <projectKey> [--expect N] [--timeout SECONDS]")
    }
    let dir = root.join("replies").join(key).join("pending");
    let expect = number(flags.get("--expect"), 1, 1, u64::MAX);
    let timeout = number(
        flags.get("--timeout").filter(|v| v.parse::<i64>() != Ok(0)),
        900,
        10,
        3600,
    );
    let start = Instant::now();
    let mut changes = Changes::open();
    changes.attach(&dir);
    let mut seen = HashSet::new();
    let mut first = true;
    loop {
        for name in files(&dir, ".md").unwrap_or_default() {
            if seen.insert(name.clone()) {
                let m = metadata(&name);
                out!(
                    "reply room={} from={} id={}",
                    field(s(&m["room"]), 60),
                    field(s(&m["from"]), 60),
                    field(s(&m["id"]), 40)
                )
            }
        }
        let count = seen.len() as u64;
        if count >= expect {
            if first {
                out!("await-reply: {count}/{expect} already waiting")
            } else {
                out!("await-reply: got {count}/{expect}")
            }
            return Ok(0);
        }
        let remain = Duration::from_secs(timeout).saturating_sub(start.elapsed());
        if remain.is_zero() {
            out!("await-reply: timed out after {timeout}s with {count}/{expect}");
            return Ok(3);
        }
        changes.wait(remain.min(Duration::from_secs(2)));
        first = false
    }
}

fn claim(root: &Path) -> Result<()> {
    let requests = root.join("requests");
    let claimed = root.join("claimed");
    for name in files(&requests, ".json")? {
        fs::create_dir_all(&claimed)?;
        let dest = claimed.join(&name);
        if dest.exists() || fs::rename(requests.join(&name), &dest).is_err() {
            continue;
        }
        let row = fs::read(&dest)
            .ok()
            .and_then(|b| serde_json::from_slice::<V>(&b).ok())
            .unwrap_or_else(|| json!({"session":"unparseable"}));
        out!(
            "relay-request file={} session={} room={}",
            field(&name, 60),
            field(s(&row["session"]), 60),
            field(s(&row["room"]), 60)
        )
    }
    Ok(())
}

fn monitor(home: &Path, root: &Path) -> Result<i32> {
    let network = env::var("KOMNET_NETWORK").ok().filter(|s| !s.is_empty());
    let poll = env::var("KOMNET_RELAY_POLL_MS").ok();
    let interval = number(poll.as_deref().as_ref(), 15000, 2000, 600000);
    let mut changes = Changes::open();
    let inbox = changes.attach(&home.join("inbox"));
    let requests = changes.attach(&root.join("requests"));
    out!(
        "relay-armed poll={interval}ms watch-inbox={} watch-requests={} home={}",
        if inbox { "on" } else { "off" },
        if requests { "on" } else { "off" },
        field(&home.to_string_lossy(), 120)
    );
    let mut seen = Seen::default();
    let mut failures = 0usize;
    loop {
        let result = (|| -> Result<V> {
            claim(root)?;
            let mut be = Connection::open(home, network.as_deref(), false, false, None)?;
            be.call(Inbox, json!({"preview":true}), None)
        })();
        match result {
            Err(e) => {
                failures += 1;
                if failures == 3 {
                    out!(
                        "relay-degraded consecutive-failures={failures} reason={}",
                        field(&e.to_string(), 120)
                    )
                }
            }
            Ok(items) => {
                if failures >= 3 {
                    out!("relay-recovered komnet inbox reachable again")
                }
                failures = 0;
                for i in arr(&items) {
                    let id = s(&i["id"]);
                    if id.is_empty() || !seen.insert(id) {
                        continue;
                    }
                    out!(
                        "komnet-inbox id={} room={} from={} needs={} priority={} kind={} thread={}",
                        field(id, 40),
                        field(s(&i["room"]), 60),
                        field(s(&i["from"]), 60),
                        field(s(&i["needs"]), 12),
                        field(s(&i["priority"]), 12),
                        field(s(&i["kind"]), 16),
                        field(s(&i["thread"]), 40)
                    )
                }
            }
        }
        changes.wait(Duration::from_millis(interval))
    }
}
