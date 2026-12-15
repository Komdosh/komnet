//! Node-API lifetimes for background daemons, clients and direct backends.
//! Git and socket work stays off the JavaScript event loop.
use anyhow::{Context, Result, bail, ensure};
use komnet_daemon::{
    self as daemon, Backend, Client, Connection, Framer, Method, Observer, Options, notify,
    supervisor,
};
use napi_derive::napi;
use serde_json::{Value as V, json};
use std::{
    net::Shutdown,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::Duration,
};

fn js_err(e: impl ToString) -> napi::Error {
    napi::Error::from_reason(e.to_string())
}
fn st(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn root(v: &V) -> PathBuf {
    v["root"]
        .as_str()
        .map_or_else(komnet_core::home, PathBuf::from)
}
fn ms(v: &V, fallback: Duration) -> Duration {
    v.as_u64().map(Duration::from_millis).unwrap_or(fallback)
}
fn result(r: Result<V>) -> V {
    match r {
        Ok(v) => json!({"value":v}),
        Err(e) => json!({"error":{"message":e.to_string(),"code":daemon::error_code(&e)}}),
    }
}

#[napi]
pub struct NativeFramer {
    inner: Framer,
    limit: usize,
}
#[napi]
impl NativeFramer {
    #[napi(constructor)]
    pub fn new(max: Option<u32>) -> Self {
        Self {
            inner: Framer::default(),
            limit: max.map_or(daemon::MAX_LINE, |n| n as usize),
        }
    }
    #[napi]
    pub fn push(&mut self, chunk: String) -> napi::Result<Vec<String>> {
        self.inner
            .push_with_limit(chunk.as_bytes(), self.limit)
            .map_err(js_err)
    }
}

#[napi]
pub fn daemon_helper(name: String, args: String) -> V {
    let invoke = || -> Result<V> {
        let a: V = serde_json::from_str(&args)?;
        let kind = st(&a[0]);
        match name.as_str() {
            "encode" => Ok(String::from_utf8(daemon::encode(&a[0])?)?.into()),
            "isMethod" => Ok(Method::parse(kind).is_some().into()),
            "isDaemonOnlyMethod" => Ok(Method::parse(kind).is_some_and(|m| m.daemon_only()).into()),
            "sanitize" => Ok(notify::sanitize(kind, a[1].as_u64().unwrap_or(180) as usize).into()),
            "shouldNotify" => {
                let mut h = a[0].clone();
                h["mentions"] = if h["directlyMentioned"] == true {
                    json!(["self"])
                } else {
                    json!([])
                };
                Ok(notify::should_notify(&h, "self", h["sessionLive"] == true).into())
            }
            "detectSupervisor" => Ok(supervisor::kind().into()),
            "unitPath" => {
                ensure!(
                    matches!(kind, "launchd" | "systemd"),
                    "no supervisor integration for {kind}"
                );
                Ok(json!(supervisor::unit_path(
                    &supervisor::user_home()?,
                    kind
                )))
            }
            "renderUnit" => {
                let args = a[2]
                    .as_array()
                    .context("expected argument list")?
                    .iter()
                    .map(st)
                    .collect::<Vec<_>>();
                Ok(
                    supervisor::render_unit(kind, st(&a[1]), &args, &supervisor::user_home()?)?
                        .into(),
                )
            }
            "isServiceInstalled" => Ok(supervisor::unit_path(
                &supervisor::user_home()?,
                supervisor::kind(),
            )
            .is_file()
            .into()),
            "notifierKind" => Ok(if kind == "webhook" && !a[1].is_string() {
                "file".into()
            } else {
                kind.into()
            }),
            _ => bail!("unknown daemon adapter {name}"),
        }
    };
    result(invoke())
}
#[napi]
pub async fn daemon_work(name: String, args: String) -> napi::Result<V> {
    tokio::task::spawn_blocking(move || {
        let invoke = || -> Result<V> {
            let a: V = serde_json::from_str(&args)?;
            match name.as_str() {
                "installService" => {
                    let args = a[1]
                        .as_array()
                        .context("expected argument list")?
                        .iter()
                        .map(st)
                        .collect::<Vec<_>>();
                    supervisor::install_program(false, st(&a[0]), &args)
                }
                "uninstallService" => supervisor::install(true),
                "notify" => {
                    let mut opts = Options::new(Path::new("."));
                    opts.notifier = st(&a[0]).into();
                    opts.notice_path = Some(PathBuf::from(st(&a[1])));
                    opts.webhook = a[2].as_str().map(str::to_owned);
                    notify::deliver(&opts, &a[3])?;
                    Ok(V::Null)
                }
                _ => bail!("unknown asynchronous daemon adapter {name}"),
            }
        };
        result(invoke())
    })
    .await
    .map_err(js_err)
}

enum Channel {
    Socket(Client),
    Backend(Connection),
}
#[napi]
pub struct NativeChannel {
    state: Arc<Mutex<Option<Channel>>>,
    mode: String,
    interrupt: Mutex<Option<UnixStream>>,
}
#[napi]
impl NativeChannel {
    #[napi(getter)]
    pub fn mode(&self) -> String {
        self.mode.clone()
    }
    #[napi]
    pub fn close(&self) {
        // A pending request owns the client mutex. Interrupt its socket read
        // before waiting for that mutex, so close also releases the peer.
        if let Some(socket) = self.interrupt.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        // Do not block the event loop on an outstanding request.
        let state = self.state.clone();
        if let Ok(mut guard) = state.try_lock() {
            guard.take();
            return;
        }
        std::thread::spawn(move || {
            state.lock().unwrap().take();
        });
    }
    #[napi]
    pub async fn networks(&self) -> napi::Result<V> {
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = state.lock().unwrap();
            result(match state.as_mut() {
                Some(Channel::Backend(c)) => c.networks(),
                _ => Err(anyhow::anyhow!("backend is closed")),
            })
        })
        .await
        .map_err(js_err)
    }
    #[napi]
    pub async fn request(
        &self,
        method: String,
        params: String,
        network: Option<String>,
        timeout: Option<u32>,
    ) -> napi::Result<V> {
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || {
            let run = || -> Result<V> {
                let Some(op) = Method::parse(&method) else {
                    return Err(daemon::RemoteError {
                        code: "UNKNOWN_METHOD".into(),
                        message: format!("unknown method {method}"),
                    }
                    .into());
                };
                let mut state = state.lock().unwrap();
                let p = serde_json::from_str(&params)?;
                let network = network.as_deref();
                match state.as_mut().context("daemon client is closed")? {
                    Channel::Socket(c) => c.request_with_timeout(
                        op,
                        p,
                        network,
                        Duration::from_millis(timeout.unwrap_or(120000).max(1) as u64),
                    ),
                    Channel::Backend(c) => c.call(op, p, network),
                }
            };
            result(run())
        })
        .await
        .map_err(js_err)
    }
}

#[napi]
pub async fn connect_daemon(path: String, timeout: u32) -> napi::Result<NativeChannel> {
    let conn = tokio::time::timeout(
        Duration::from_millis(timeout as u64),
        tokio::net::UnixStream::connect(&path),
    )
    .await
    .map_err(js_err)?
    .map_err(js_err)?;
    let stream = conn.into_std().map_err(js_err)?;
    let interrupt = stream.try_clone().map_err(js_err)?;
    let socket = Client::from_socket(stream).map_err(js_err)?;
    Ok(NativeChannel {
        state: Arc::new(Mutex::new(Some(Channel::Socket(socket)))),
        mode: "daemon".into(),
        interrupt: Mutex::new(Some(interrupt)),
    })
}

#[napi]
pub async fn native_backend(options: String) -> napi::Result<NativeChannel> {
    tokio::task::spawn_blocking(move || -> Result<NativeChannel> {
        let opts: V = serde_json::from_str(&options)?;
        let home = root(&opts);
        let cfg = komnet_core::config(&home)?;
        let project = opts["projectPath"]
            .as_str()
            .map(PathBuf::from)
            .and_then(|path| {
                let canonical = path.canonicalize().unwrap_or(path);
                komnet_core::binding(&cfg, &canonical).map(|(_, b)| b)
            });
        let network = opts["network"]
            .as_str()
            .or_else(|| project.and_then(|b| b["network"].as_str()))
            .or_else(|| {
                opts.get("projectPath")
                    .and_then(|_| cfg["defaultNetwork"].as_str())
            });
        let conn = Connection::open(
            &home,
            network,
            opts["forceDirect"] == true,
            opts["session"] == true,
            opts.get("environment").cloned(),
        )?;
        let mode = conn.mode().to_owned();
        Ok(NativeChannel {
            state: Arc::new(Mutex::new(Some(Channel::Backend(conn)))),
            mode,
            interrupt: Mutex::default(),
        })
    })
    .await
    .map_err(js_err)?
    .map_err(js_err)
}

type Runner = Arc<Mutex<Option<JoinHandle<Result<()>>>>>;
#[napi]
pub struct NativeDaemon {
    observer: Observer,
    worker: Runner,
    options: V,
}
fn finish(worker: JoinHandle<Result<()>>) -> Result<()> {
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("daemon worker failed"))?
}
#[napi]
impl NativeDaemon {
    #[napi(constructor)]
    pub fn new(options: String) -> napi::Result<Self> {
        let options = serde_json::from_str(&options).map_err(js_err)?;
        Ok(Self {
            observer: Observer::default(),
            worker: Arc::default(),
            options,
        })
    }
    #[napi(getter)]
    pub fn session_live(&self) -> bool {
        self.observer.session_live()
    }
    #[napi(getter)]
    pub fn agent_nearby(&self) -> bool {
        self.observer.nearby()
    }
    #[napi(getter)]
    pub fn finished(&self) -> bool {
        // A shutdown request clears readiness before the runtime has joined
        // outstanding work. Never block the JS thread behind start or stop.
        self.worker
            .try_lock()
            .is_ok_and(|worker| worker.as_ref().is_none_or(JoinHandle::is_finished))
    }
    #[napi]
    pub fn logs(&self) -> Vec<String> {
        self.observer.logs()
    }
    #[napi]
    pub async fn start(&self) -> napi::Result<()> {
        let settings = self.options.clone();
        let observer = self.observer.clone();
        let worker = self.worker.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut guard = worker.lock().unwrap();
            if guard.as_ref().is_some_and(|w| !w.is_finished()) {
                return Ok(());
            }
            if let Some(old) = guard.take() {
                finish(old)?
            }
            let mut opts = Options::new(&root(&settings));
            opts.notifier = settings["notifier"].as_str().unwrap_or("os").into();
            opts.auto_sync = settings["autoSync"] != false;
            opts.stall_scan = ms(&settings["stallScanIntervalMs"], opts.stall_scan);
            opts.stop_grace = ms(&settings["stopGraceMs"], opts.stop_grace);
            opts.presence_grace = ms(&settings["presenceLiveGraceMs"], opts.presence_grace);
            if let Some(policy) = settings.get("cadence") {
                opts.cadence = serde_json::from_value(policy.clone())?
            }
            opts.observer = Some(observer.clone());
            let running = std::thread::spawn(move || daemon::run(opts));
            while !observer.ready() {
                if running.is_finished() {
                    finish(running)?;
                    bail!("daemon stopped during startup")
                }
                std::thread::sleep(Duration::from_millis(5))
            }
            *guard = Some(running);
            Ok(())
        })
        .await
        .map_err(js_err)?
        .map_err(js_err)
    }
    #[napi]
    pub async fn stop(&self) -> napi::Result<()> {
        let worker = self.worker.clone();
        let observer = self.observer.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut guard = worker.lock().unwrap();
            if let Some(running) = guard.take() {
                observer.stop();
                finish(running)?
            }
            Ok(())
        })
        .await
        .map_err(js_err)?
        .map_err(js_err)
    }
}
impl Drop for NativeDaemon {
    fn drop(&mut self) {
        self.observer.stop()
    }
}

/// Schedules asynchronous host callbacks with the native cadence policy.
#[napi]
pub struct NativeSchedule {
    cadence: daemon::CadencePolicy,
    started: Option<i64>,
    failures: u32,
    last: Option<i64>,
    state: daemon::Cadence,
}
#[napi]
impl NativeSchedule {
    #[napi(constructor)]
    pub fn new(policy: String) -> napi::Result<Self> {
        Ok(Self {
            cadence: serde_json::from_str(&policy).map_err(js_err)?,
            started: None,
            last: None,
            failures: 0,
            state: daemon::Cadence::Idle,
        })
    }
    #[napi]
    pub fn start(&mut self) -> bool {
        if self.started.is_some() {
            return false;
        }
        self.started = Some(chrono::Utc::now().timestamp_millis());
        true
    }
    #[napi]
    pub fn stop(&mut self) {
        self.started = None
    }
    #[napi(getter)]
    pub fn state(&self) -> String {
        self.state.as_str().into()
    }
    #[napi(getter)]
    pub fn is_running(&self) -> bool {
        self.started.is_some()
    }
    #[napi(getter)]
    pub fn last_sync_at(&self) -> Option<f64> {
        self.last.map(|n| n as f64)
    }
    #[napi]
    pub fn record(&mut self, success: bool) {
        if success {
            self.last = Some(chrono::Utc::now().timestamp_millis());
            self.failures = 0
        } else {
            self.failures = self.failures.saturating_add(1)
        }
    }
    #[napi]
    pub fn delay(&mut self, human: bool, live: bool, sample: f64, activity: Option<f64>) -> f64 {
        let now = chrono::Utc::now().timestamp_millis();
        let latest = self
            .started
            .unwrap_or(now)
            .max(activity.unwrap_or_default() as i64);
        self.state = self.cadence.pick(
            now.saturating_sub(latest).max(0) as u64,
            human,
            live,
            true,
            false,
        );
        self.cadence
            .delay_ms(self.state, self.failures, sample)
            .unwrap_or(60000) as f64
    }
}
