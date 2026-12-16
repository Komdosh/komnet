use crate::{Cadence, Framer, Method, Request, encode, notify};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as V, json};
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[cfg(windows)]
use tokio::net::windows::named_pipe::NamedPipeServer as ServerStream;
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream as ServerStream};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Notify, mpsc, watch},
    task::JoinSet,
};

// A full request queue can prevent the reader from reaching EOF while all
// handlers wait for the caller's inbox. Observe hangup without consuming the
// next frame. Readable readiness can persist while queued data remains unread.
#[cfg(unix)]
async fn peer_closed(socket: &ServerStream) {
    while let Ok(ready) = socket.ready(tokio::io::Interest::READABLE).await {
        if ready.is_read_closed() || ready.is_error() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub struct Options {
    pub home: PathBuf,
    pub notifier: String,
    pub webhook: Option<String>,
    pub notice_path: Option<PathBuf>,
    pub cadence: crate::CadencePolicy,
    pub observer: Option<Observer>,
    pub auto_sync: bool,
    pub presence_grace: Duration,
    pub stall_scan: Duration,
    pub stop_grace: Duration,
}
impl Options {
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_owned(),
            notifier: "os".into(),
            webhook: None,
            notice_path: None,
            cadence: crate::CadencePolicy::default(),
            observer: None,
            auto_sync: true,
            presence_grace: Duration::from_secs(3),
            stall_scan: Duration::from_secs(300),
            stop_grace: Duration::from_secs(10),
        }
    }
}

/// In-process clients can monitor the daemon without opening a socket or
/// counting observation as a user interaction. Weak handles never extend its lifetime.
#[derive(Clone, Default)]
pub struct Observer {
    daemon: Arc<Mutex<std::sync::Weak<Daemon>>>,
    logs: Arc<Mutex<std::collections::VecDeque<String>>>,
}
impl Observer {
    fn with(&self, ready: impl FnOnce(&Daemon) -> bool) -> bool {
        self.daemon
            .lock()
            .unwrap()
            .upgrade()
            .is_some_and(|d| ready(&d))
    }
    pub fn ready(&self) -> bool {
        self.with(|d| !*d.stop.borrow())
    }
    pub fn session_live(&self) -> bool {
        self.with(|d| !d.state.lock().unwrap().sessions.is_empty())
    }
    pub fn nearby(&self) -> bool {
        self.with(Daemon::nearby)
    }
    pub fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().drain(..).collect()
    }
    pub fn stop(&self) {
        self.with(|d| d.stop.send_replace(true));
    }
}

struct State {
    sessions: HashMap<u64, String>,
    loops: HashMap<String, Arc<Poll>>,
    last_local: Option<Instant>,
    session_epoch: u64,
}
struct Poll {
    wake: Notify,
    status: Mutex<(Cadence, Option<i64>)>,
    last_scan: Mutex<Option<Instant>>,
    activation: Mutex<Vec<Instant>>,
}
impl Default for Poll {
    fn default() -> Self {
        Self {
            wake: Notify::new(),
            status: Mutex::new((Cadence::Idle, None)),
            last_scan: Mutex::new(None),
            activation: Mutex::new(vec![]),
        }
    }
}
struct Daemon {
    options: Options,
    state: Mutex<State>,
    stop: watch::Sender<bool>,
}
fn text(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Daemon {
    fn log(&self, message: &str) {
        let line = format!("{} {message}", now());
        if let Some(observer) = &self.options.observer {
            let mut logs = observer.logs.lock().unwrap();
            if logs.len() >= 512 {
                logs.pop_front();
            }
            logs.push_back(line.clone());
        } else {
            let _ = writeln!(std::io::stderr(), "{line}");
        }
        if let Ok(mut log) = crate::private_file()
            .create(true)
            .append(true)
            .open(self.options.home.join("logs/daemon.log"))
        {
            let _ = writeln!(log, "{line}");
        }
    }
    fn sessions(&self, id: &str) -> usize {
        self.state
            .lock()
            .unwrap()
            .sessions
            .values()
            .filter(|n| *n == id)
            .count()
    }
    fn nearby(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.sessions.is_empty()
            || state
                .last_local
                .is_some_and(|at| at.elapsed() < Duration::from_secs(120))
    }
    fn invoke(&self, n: &str, method: &str, p: V) -> Result<V> {
        komnet_core::dispatch(&self.options.home, Some(n), method, &p)
    }
    fn register(self: &Arc<Self>, connection: u64, network: Option<&str>) -> usize {
        let mut state = self.state.lock().unwrap();
        let previous = state.sessions.remove(&connection);
        if let Some(id) = network {
            state.sessions.insert(connection, id.to_string());
        }
        if previous.is_none() && network.is_none() {
            return 0;
        }
        state.session_epoch = state.session_epoch.wrapping_add(1);
        let epoch = state.session_epoch;
        let selected = network.or(previous.as_deref());
        let total = state
            .sessions
            .values()
            .filter(|n| Some(n.as_str()) == selected)
            .count();
        if !state.sessions.is_empty() {
            for network in state.sessions.values() {
                if let Some(p) = state.loops.get(network) {
                    p.wake.notify_one()
                }
            }
            let this = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(this.options.presence_grace).await;
                let _ = tokio::task::spawn_blocking(move || {
                    let active = {
                        let state = this.state.lock().unwrap();
                        if epoch != state.session_epoch {
                            return;
                        }
                        state
                            .sessions
                            .values()
                            .cloned()
                            .collect::<std::collections::BTreeSet<_>>()
                    };
                    for n in active {
                        if *this.stop.borrow() || this.sessions(&n) == 0 {
                            continue;
                        }
                        if let Err(e) = this.invoke(&n, "announce", json!({"status":"live"})) {
                            this.log(&format!("presence publish failed: {e}"))
                        }
                    }
                })
                .await;
            });
        }
        total
    }
    fn load(self: &Arc<Self>) -> Result<V> {
        let cfg = komnet_core::config(&self.options.home)?;
        let nets = cfg["networks"].as_object().context("missing networks")?;
        let mut state = self.state.lock().unwrap();
        state.loops.retain(|n, p| {
            if nets.contains_key(n) {
                true
            } else {
                p.wake.notify_one();
                false
            }
        });
        for n in nets.keys() {
            if state.loops.contains_key(n) {
                continue;
            }
            let poll = Arc::new(Poll::default());
            state.loops.insert(n.clone(), poll.clone());
            if self.options.auto_sync {
                tokio::spawn(self.clone().poll(n.clone(), poll));
            }
        }
        Ok(cfg)
    }
    async fn poll(self: Arc<Self>, n: String, poll: Arc<Poll>) {
        let mut activity = Instant::now();
        let mut failures = 0u32;
        let mut stop = self.stop.subscribe();
        let mut sealing = None;
        loop {
            if *stop.borrow()
                || !self
                    .state
                    .lock()
                    .unwrap()
                    .loops
                    .get(&n)
                    .is_some_and(|p| Arc::ptr_eq(p, &poll))
            {
                break;
            }
            let this = self.clone();
            let name = n.clone();
            let result = tokio::task::spawn_blocking(move || {
                let report = this.invoke(&name, "sync", json!({}))?;
                this.on_report(&name, &report);
                let status = this.invoke(&name, "status", json!({}))?;
                this.refresh_presence(&name, &status);
                Ok::<_, anyhow::Error>((
                    report["recorded"].as_u64().unwrap_or_default() > 0,
                    status["pendingHuman"].as_u64().unwrap_or_default() > 0,
                ))
            })
            .await;
            if *stop.borrow() {
                break;
            }
            let mut human = false;
            match result {
                Ok(Ok((recorded, pending))) => {
                    if recorded {
                        activity = Instant::now()
                    }
                    human = pending;
                    failures = 0;
                    poll.status.lock().unwrap().1 = Some(chrono::Utc::now().timestamp_millis());
                    // A seal can span many polls. Keep syncing without queuing
                    // additional passes behind the active one.
                    if sealing
                        .as_ref()
                        .is_none_or(tokio::task::JoinHandle::is_finished)
                    {
                        let this = self.clone();
                        let net = n.clone();
                        sealing = Some(tokio::task::spawn_blocking(move || this.seal_due(&net)));
                    }
                }
                other => {
                    failures = failures.saturating_add(1);
                    let error = match other {
                        Err(e) => e.to_string(),
                        Ok(Err(e)) => e.to_string(),
                        _ => unreachable!(),
                    };
                    self.log(&format!("sync failed [{n}]: {error}"));
                }
            }
            let state = self.options.cadence.pick(
                activity.elapsed().as_millis() as u64,
                human,
                self.nearby(),
                true,
                false,
            );
            poll.status.lock().unwrap().0 = state;
            let ms = self
                .options
                .cadence
                .delay_ms(state, failures, rand::random())
                .unwrap_or(60000);
            tokio::select! {_=stop.changed()=>break,_=tokio::time::sleep(Duration::from_millis(ms))=>{},_=poll.wake.notified()=>{}}
        }
    }
    fn seal_due(&self, net: &str) {
        if *self.stop.borrow() {
            return;
        }
        let Ok(due) = self.invoke(net, "roomsNeedingSeal", json!({})) else {
            return;
        };
        for room in rows(&due) {
            if *self.stop.borrow() {
                break;
            }
            if let Err(e) =
                self.invoke(net, "seal", json!({"room":room["roomId"],"automatic":true}))
            {
                self.log(&format!("[{net}] seal failed: {e}"))
            }
        }
    }
    // A peer awaiting an answer can still see this attached session. No
    // unanswered mail means no refresh. Core throttles writes to one per live window.
    fn refresh_presence(&self, network: &str, status: &V) {
        if status["pending"].as_u64().unwrap_or_default() > 0
            && self.sessions(network) > 0
            && !*self.stop.borrow()
            && let Err(e) = self.invoke(network, "announce", json!({"status":"live"}))
        {
            self.log(&format!("presence refresh failed: {e}"))
        }
    }
    fn on_report(&self, n: &str, r: &V) {
        let Some(poll) = self.state.lock().unwrap().loops.get(n).cloned() else {
            return;
        };
        for a in rows(&r["anomalies"]) {
            self.log(&format!(
                "[{n}] PROTOCOL ANOMALY {} {}",
                text(&a["status"]),
                text(&a["path"])
            ))
        }
        for a in rows(&r["repaired"]) {
            self.log(&format!(
                "[{n}] discarded debris of an interrupted write in {}: {}",
                text(&a["worktree"]),
                a["paths"]
            ))
        }
        if r["delivered"].as_u64().unwrap_or_default() > 0 {
            self.log(&format!("[{n}] delivered {} message(s)", r["delivered"]))
        }
        let cfg = komnet_core::config(&self.options.home).unwrap_or_default();
        let agent = text(&cfg["agent"]["id"]);
        let nearby = self.nearby();
        let notable = rows(&r["deliveredMessages"])
            .iter()
            .filter(|m| notify::should_notify(&m["header"], agent, nearby))
            .collect::<Vec<_>>();
        if !notable.is_empty() {
            let notification = notify::summarize(&notable);
            if let Err(e) = notify::deliver(&self.options, &notification) {
                self.log(&format!("notify failed: {e}"))
            }
            if !self.nearby()
                && let Ok(policy) = self.invoke(n, "policy", json!({}))
            {
                let activation = &policy["policy"]["activation"];
                if let Err(e) = notify::activate(activation, &mut poll.activation.lock().unwrap()) {
                    self.log(&format!("activation failed [{n}]: {e}"))
                }
            }
        }
        let mut last = poll.last_scan.lock().unwrap();
        if last.is_none_or(|t| t.elapsed() >= self.options.stall_scan) {
            *last = Some(Instant::now());
            if let Err(e) = self.stalled(n) {
                self.log(&format!("stalled-work scan failed: {e}"))
            }
        }
    }
    fn stalled(&self, n: &str) -> Result<()> {
        let agenda = self.invoke(n, "agenda", json!({"includeUnclaimed":false}))?;
        let stalled = rows(&agenda["entries"])
            .iter()
            .filter(|e| e["needsAttention"] == true)
            .collect::<Vec<_>>();
        let key = |e: &V| {
            format!(
                "{}:{}",
                text(&e["status"]["task"]["id"]),
                text(&e["status"]["health"])
            )
        };
        let current = stalled.iter().map(|e| key(e)).collect::<Vec<_>>();
        let previous = self.invoke(n, "stalled", json!({"current":current}))?;
        let fresh = stalled
            .iter()
            .filter(|e| !rows(&previous).iter().any(|k| k == &key(e)))
            .collect::<Vec<_>>();
        if fresh.is_empty() {
            return Ok(());
        }
        let title = if fresh.len() == 1 {
            format!("task {}", text(&fresh[0]["status"]["health"]))
        } else {
            format!("{} tasks need attention", fresh.len())
        };
        let body = fresh
            .iter()
            .map(|e| {
                format!(
                    "{} · {} (#{})",
                    text(&e["status"]["health"]),
                    text(&e["status"]["task"]["title"]),
                    text(&e["room"])
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        notify::deliver(&self.options, &json!({"title":title,"body":body}))
    }

    fn dispatch(
        self: &Arc<Self>,
        connection: u64,
        r: Request,
        peer: &watch::Receiver<()>,
    ) -> Result<V> {
        let cfg = self.load()?;
        let pid = std::process::id();
        let nets = cfg["networks"]
            .as_object()
            .context("no networks configured")?;
        if r.method == Method::Ping {
            return Ok(
                json!({"pong":true,"pid":pid,"agent":cfg["agent"]["id"],"networks":nets.keys().collect::<Vec<_>>(),"defaultNetwork":cfg["defaultNetwork"]}),
            );
        }
        if r.method == Method::Shutdown {
            return Ok(json!({"stopping":true,"pid":pid}));
        }
        if r.method == Method::SessionClose {
            let count = self.register(connection, None);
            return Ok(json!({"sessionLive":count>0,"sessions":count}));
        }
        let network = r
            .network
            .as_deref()
            .or_else(|| cfg["defaultNetwork"].as_str())
            .or_else(|| {
                if nets.len() == 1 {
                    nets.keys().next().map(String::as_str)
                } else {
                    None
                }
            })
            .context("several networks configured; specify one")?;
        let poll = {
            let mut state = self.state.lock().unwrap();
            let p = state
                .loops
                .get(network)
                .cloned()
                .with_context(|| format!("unknown network {network}"))?;
            let wake = state
                .last_local
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
            state.last_local = Some(Instant::now());
            if wake {
                for (id, poll) in &state.loops {
                    if id != network || !matches!(r.method, Method::Sync | Method::SessionOpen) {
                        poll.wake.notify_one()
                    }
                }
            }
            p
        };
        if r.method == Method::SessionOpen {
            // Registration wakes this network's poller. Finish the profile
            // write first so the handshake doesn't race its own sync for the lock.
            let mut reply = json!({"sessionLive":true});
            if let Some(environment) = r.params.get("environment") {
                let role = r.params.get("projectRole");
                let input = role.map_or_else(|| json!({}), |role| json!({"role":role}));
                match self.invoke(
                    network,
                    "profileUpdate",
                    json!({"input":input,"environment":environment}),
                ) {
                    Ok(_) if role.is_some() => reply["projectRoleApplied"] = json!(true),
                    Ok(_) => (),
                    Err(e) => self.log(&format!("agent profile publish failed: {e}")),
                }
            }
            reply["sessions"] = json!(self.register(connection, Some(network)));
            return Ok(reply);
        }
        if r.method == Method::WaitInbox {
            return komnet_core::Network::open(&self.options.home, Some(network))?
                .wait_while(&r.params["query"], || {
                    !*self.stop.borrow() && peer.has_changed().is_ok()
                });
        }
        let mut value = self.invoke(network, r.method.as_str(), r.params)?;
        match r.method {
            Method::Status => {
                let sessions = self.sessions(network);
                let (cadence, last) = *poll.status.lock().unwrap();
                value["daemon"] = json!({"pid":pid,"socket":self.options.home.join("daemon.sock"),"sessionLive":sessions>0,"sessions":sessions,"cadence":cadence.as_str(),"loopRunning":self.options.auto_sync,"lastLoopSyncAt":last});
            }
            Method::Presence => {
                for row in value.as_array_mut().into_iter().flatten() {
                    if row["id"] == cfg["agent"]["id"] {
                        row["status"] = json!(if self.sessions(network) > 0 {
                            "live"
                        } else {
                            "away"
                        })
                    }
                }
            }
            Method::Sync => {
                self.on_report(network, &value);
                if self.sessions(network) > 0
                    && let Ok(status) = self.invoke(network, "status", json!({}))
                {
                    self.refresh_presence(network, &status);
                }
            }
            Method::Send
            | Method::Answer
            | Method::RoomCreate
            | Method::RoomJoin
            | Method::Handshake
            | Method::TaskCreate
            | Method::TaskUpdate
            | Method::TaskClaim
            | Method::ReviewRequest
            | Method::ReviewUpdate
            | Method::Claim
            | Method::ClaimRelease
            | Method::MachineRoom => poll.wake.notify_one(),
            _ => {}
        }
        Ok(value)
    }

    fn parse_request(line: &str) -> Result<Request, V> {
        let Ok(v) = serde_json::from_str::<V>(line) else {
            return Err(json!({"id":0,"ok":false,"error":{"message":"malformed JSON"}}));
        };
        let id = v["id"].as_u64().unwrap_or_default();
        let name = text(&v["method"]);
        if Method::parse(name).is_none() {
            return Err(
                json!({"id":id,"ok":false,"error":{"code":"UNKNOWN_METHOD","message":format!("unknown method {name}")}}),
            );
        }
        serde_json::from_value(v)
            .map_err(|_| json!({"id":id,"ok":false,"error":{"message":"malformed request"}}))
    }

    fn process(
        self: &Arc<Self>,
        connection: u64,
        request: Request,
        peer: &watch::Receiver<()>,
    ) -> (V, bool) {
        let id = request.id;
        let shutdown = request.method == Method::Shutdown;
        match self.dispatch(connection, request, peer) {
            Ok(result) => (json!({"id":id,"ok":true,"result":result}), shutdown),
            Err(e) => {
                let mut error = json!({"message":e.to_string()});
                let code = komnet_core::error_code(&e);
                if !matches!(code, "" | "ERROR") {
                    error["code"] = json!(code)
                }
                (json!({"id":id,"ok":false,"error":error}), false)
            }
        }
    }

    async fn connection(self: Arc<Self>, id: u64, socket: ServerStream) -> Result<()> {
        // Keep reading while a long inbox wait is running. EOF drops the
        // signal sender and cancels all waits on the connection.
        #[cfg(unix)]
        let (mut reader, mut writer) = socket.into_split();
        #[cfg(windows)]
        let handle = std::os::windows::io::AsRawHandle::as_raw_handle(&socket) as usize;
        #[cfg(windows)]
        let (mut reader, mut writer) = tokio::io::split(socket);
        let (send, mut requests) = mpsc::channel(2);
        let (connected, peer) = watch::channel(());
        tokio::spawn(async move {
            let mut connected = Some(connected);
            let mut buf = [0; 8192];
            let mut framer = Framer::default();
            loop {
                let read = tokio::select! {
                    _ = send.closed() => break,
                    result = reader.read(&mut buf) => result
                };
                let Ok(n) = read else { break };
                if n == 0 {
                    break;
                }
                match framer.push(&buf[..n]) {
                    Ok(lines) => {
                        for line in lines {
                            #[cfg(unix)]
                            let closed = peer_closed(reader.as_ref());
                            #[cfg(windows)]
                            let closed = crate::windows::peer_closed(handle);
                            let permit = tokio::select! {
                                biased;
                                result = send.reserve() => result,
                                _ = closed, if connected.is_some() => {
                                    // Cancel waits while retaining already received requests.
                                    connected.take();
                                    send.reserve().await
                                }
                            };
                            let Ok(permit) = permit else { return };
                            permit.send(Ok(line));
                        }
                    }
                    Err(e) => {
                        drop(connected);
                        let _ = send.send(Err(e)).await;
                        break;
                    }
                }
            }
        });
        let mut stop = self.stop.subscribe();
        // Replies carry request IDs and may finish out of order. Bound work per
        // peer, serialize session changes, and use one writer for complete frames.
        let mut jobs = JoinSet::new();
        let mut open = true;
        while !*stop.borrow() && (open || !jobs.is_empty()) {
            let (response, shutdown) = tokio::select! {
                _ = stop.changed() => break,
                Some(completed) = jobs.join_next() => completed?,
                next = requests.recv(), if open && jobs.len() < 16 => {
                    let Some(frame) = next else {
                        open = false;
                        continue;
                    };
                    let line = match frame {
                        Ok(line) => line,
                        Err(e) => {
                            let response = json!({"id":0,"ok":false,"error":{"message":e.to_string()}});
                            writer.write_all(&encode(&response)?).await?;
                            break;
                        }
                    };
                    let request = match Self::parse_request(&line) {
                        Ok(r) => r,
                        Err(response) => {
                            writer.write_all(&encode(&response)?).await?;
                            continue;
                        }
                    };
                    let session = matches!(request.method, Method::SessionOpen | Method::SessionClose);
                    let this = self.clone();
                    let peer = peer.clone();
                    let work = move || this.process(id, request, &peer);
                    if !session {
                        jobs.spawn_blocking(work);
                        continue;
                    }
                    tokio::task::spawn_blocking(work).await?
                }
            };
            let wrote = writer.write_all(&encode(&response)?).await;
            if shutdown {
                self.stop.send_replace(true);
                return Ok(());
            }
            wrote?;
        }
        Ok(())
    }
}

pub async fn serve(options: Options) -> Result<()> {
    let home = &options.home;
    ensure!(
        home.join("config.yaml").exists(),
        "no config at {}/config.yaml — run: komnet init",
        home.display()
    );
    fs::create_dir_all(home.join("logs"))?;
    let path = home.join("daemon.sock");
    let guard = crate::private_file()
        .read(true)
        .write(true)
        .truncate(false)
        .create(true)
        .open(home.join("daemon.lock"))?;
    guard.try_lock().with_context(|| {
        format!(
            "another komnet daemon is already running on {}",
            path.display()
        )
    })?;
    #[cfg(unix)]
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        ensure!(
            metadata.file_type().is_socket(),
            "refusing to replace non-socket {}",
            path.display()
        );
        match ServerStream::connect(&path).await {
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => fs::remove_file(&path)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => anyhow::bail!(
                "another komnet daemon is already running on {}",
                path.display()
            ),
        }
    }
    // Embedded instances share the host process. Only the standalone daemon owns signals.
    let (mut term, mut interrupt) = options
        .observer
        .is_none()
        .then(crate::shutdown_signals)
        .transpose()?
        .unzip();
    #[cfg(unix)]
    let (listener, inode) = {
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        (listener, fs::metadata(&path)?.ino())
    };
    #[cfg(windows)]
    let mut listener = crate::windows::Listener::bind(&path)?;
    let (stop, mut stopping) = watch::channel(false);
    let daemon = Arc::new(Daemon {
        options,
        state: Mutex::new(State {
            sessions: HashMap::new(),
            loops: HashMap::new(),
            last_local: None,
            session_epoch: 0,
        }),
        stop,
    });
    daemon.load()?;
    daemon.log(&format!("daemon ready on {}", path.display()));
    if let Some(o) = &daemon.options.observer {
        *o.daemon.lock().unwrap() = Arc::downgrade(&daemon)
    }
    let mut clients = JoinSet::new();
    let mut next = 0u64;
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let mut modified = fs::metadata(daemon.options.home.join("config.yaml"))?.modified()?;
    loop {
        tokio::select! {
        _=async{term.as_mut().unwrap().recv().await},if term.is_some()=>break,
        _=async{interrupt.as_mut().unwrap().recv().await},if interrupt.is_some()=>break,
        _=stopping.changed()=>break,
        Some(_)=clients.join_next()=>{},
        _=tick.tick()=>{
        let this=daemon.clone();
        if let Ok(Ok(changed))=tokio::task::spawn_blocking(move||->Result<_>{
        let at=fs::metadata(this.options.home.join("config.yaml"))?.modified()?;
        if modified!=at{this.load()?;}
        Ok(at)
        }).await{modified=changed}
        }
        incoming=listener.accept()=>{
        let (socket,_)=incoming?;
        next+=1;
        let id=next;
        let this=daemon.clone();
        clients.spawn(async move{
        let _=this.clone().connection(id,socket).await;
        this.register(id,None);
        });
        }
        }
    }
    daemon.stop.send_replace(true);
    drop(listener);
    #[cfg(unix)]
    if fs::symlink_metadata(&path).is_ok_and(|m| m.ino() == inode) {
        fs::remove_file(&path)?
    }
    daemon.log("shutting down");
    let _ = tokio::time::timeout(daemon.options.stop_grace, async {
        while clients.join_next().await.is_some() {}
    })
    .await;
    Ok(())
}

/// The runtime joins outstanding blocking Git operations before returning.
pub fn run(options: Options) -> Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(serve(options))
}

#[cfg(test)]
#[tokio::test]
async fn session_wakes_sync_after_profile_publish() -> Result<()> {
    let home = tempfile::tempdir()?;
    let record = home.path().join("networks/team/net");
    fs::create_dir_all(&record)?;
    fs::write(record.join(".git"), "")?;
    fs::write(
        home.path().join("config.yaml"),
        "agent: {id: alice}\nnetworks: {team: {id: team}}\n",
    )?;
    let mut options = Options::new(home.path());
    // Observe the poll permit directly so the test doesn't depend on scheduling.
    options.auto_sync = false;
    let poll = Arc::new(Poll::default());
    let daemon = Arc::new(Daemon {
        options,
        state: Mutex::new(State {
            sessions: HashMap::new(),
            loops: HashMap::from([("team".into(), poll.clone())]),
            last_local: None,
            session_epoch: 0,
        }),
        stop: watch::channel(false).0,
    });
    let request = Request {
        id: 1,
        method: Method::SessionOpen,
        network: Some("team".into()),
        params: json!({"environment":{"client":"mcp","platform":"darwin","architecture":"arm64"},"projectRole":"Reviewer"}),
    };
    let during = poll.clone();
    let (published, observed) = std::sync::mpsc::channel();
    let reply = komnet_core::api::with_git_runner(
        Box::new(move |_, args, _, _| {
            if args[0] == "push" {
                assert!(
                    !std::pin::pin!(during.wake.notified()).enable(),
                    "early sync"
                );
                published.send(())?;
            }
            Ok(String::new())
        }),
        || daemon.dispatch(1, request, &watch::channel(()).1),
    )?;
    observed.try_recv()?;
    assert_eq!(reply["sessions"], 1);
    assert_eq!(reply["projectRoleApplied"], true);
    let profile = daemon.invoke("team", "profileGet", json!({}))?;
    assert_eq!(profile["role"], "Reviewer");
    assert_eq!(profile["environment"]["client"], "mcp");
    assert!(std::pin::pin!(poll.wake.notified()).enable());
    Ok(())
}
