#[cfg(windows)]
use crate::windows::{ClientStream, read_chunk};
use crate::{Framer, INBOX_DRAIN_DISABLED, Method, Request, encode};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::net::UnixStream as ClientStream;
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct RemoteError {
    pub code: String,
    pub message: String,
}
impl std::fmt::Display for RemoteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for RemoteError {}

pub fn error_code(e: &anyhow::Error) -> &str {
    e.downcast_ref::<RemoteError>()
        .map(|r| r.code.as_str())
        .unwrap_or_else(|| komnet_core::error_code(e))
}

// A signal or a spurious wakeup can interrupt a socket read. Retry just
// the read, charging every attempt to the original request deadline.
fn read_before(
    deadline: Instant,
    mut read: impl FnMut(Duration) -> std::io::Result<usize>,
) -> std::io::Result<Option<usize>> {
    use std::io::ErrorKind;
    while let Some(left) = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
    {
        match read(left) {
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            result => return result.map(Some),
        }
    }
    Ok(None)
}

// Darwin can reject SO_RCVTIMEO after the peer closes even when a final
// reply is still queued. Wait for data or hangup without changing the socket.
#[cfg(unix)]
fn read_chunk(socket: &ClientStream, bytes: &mut [u8], left: Duration) -> std::io::Result<usize> {
    use std::{io, os::fd::AsRawFd};

    let mut fd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
    // SAFETY: fd is one writable pollfd and the borrowed socket keeps it open.
    match unsafe { libc::poll(&mut fd, 1, ms) } {
        -1 => return Err(io::Error::last_os_error()),
        0 => return Err(io::ErrorKind::TimedOut.into()),
        _ => {}
    }
    // Drain queued bytes even on POLLHUP. A spurious wakeup must not block
    // past the deadline or change the blocking mode for the next request.
    // SAFETY: bytes is writable for its entire length and socket is live.
    let count = unsafe {
        libc::recv(
            fd.fd,
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            libc::MSG_DONTWAIT,
        )
    };
    usize::try_from(count).map_err(|_| io::Error::last_os_error())
}

pub struct Client {
    socket: ClientStream,
    sequence: u64,
    framer: Framer,
}
impl Client {
    pub fn connect(home: &Path) -> Result<Self> {
        Self::connect_path(&home.join("daemon.sock"))
    }
    pub fn connect_path(path: &Path) -> Result<Self> {
        Self::from_socket(
            ClientStream::connect(path)
                .with_context(|| format!("no komnet daemon at {}", path.display()))?,
        )
    }
    pub fn from_socket(socket: ClientStream) -> Result<Self> {
        #[cfg(unix)]
        socket.set_nonblocking(false)?;
        Ok(Self {
            socket,
            sequence: 0,
            framer: Framer::default(),
        })
    }
    /// Calls have independent deadlines. A transport failure never retries a write.
    pub fn request(
        &mut self,
        method: Method,
        params: Value,
        network: Option<&str>,
    ) -> Result<Value> {
        let timeout = Duration::from_secs(if method == Method::Ping { 5 } else { 120 });
        self.request_with_timeout(method, params, network, timeout)
    }
    pub fn request_with_timeout(
        &mut self,
        method: Method,
        params: Value,
        network: Option<&str>,
        timeout: Duration,
    ) -> Result<Value> {
        self.sequence += 1;
        let deadline = Instant::now() + timeout;
        self.socket.set_write_timeout(Some(timeout))?;
        self.socket.write_all(&encode(&Request {
            id: self.sequence,
            method,
            params,
            network: network.map(String::from),
        })?)?;
        let mut bytes = [0; 8192];
        loop {
            let received =
                read_before(deadline, |left| read_chunk(&self.socket, &mut bytes, left))?;
            let count = received.with_context(|| {
                format!(
                    "daemon did not answer '{}' within {}ms",
                    method.as_str(),
                    timeout.as_millis()
                )
            })?;
            if count == 0 {
                bail!("daemon connection closed")
            }
            for line in self.framer.push(&bytes[..count])? {
                let Ok(mut response) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if response["id"] != self.sequence {
                    continue;
                }
                if response["ok"] == true {
                    return Ok(response["result"].take());
                }
                let error = &response["error"];
                return Err(RemoteError {
                    code: error["code"].as_str().unwrap_or_default().into(),
                    message: error["message"]
                        .as_str()
                        .unwrap_or("daemon request failed")
                        .into(),
                }
                .into());
            }
        }
    }
    pub fn ping(&mut self) -> Result<Value> {
        self.request(Method::Ping, json!({}), None)
    }
}

pub trait Backend {
    fn mode(&self) -> &'static str;
    fn call(&mut self, method: Method, params: Value, network: Option<&str>) -> Result<Value>;
    fn networks(&mut self) -> Result<Value>;
}

/// Separate the receipt from the original message. Older daemons need
/// read-only lookups. A failed lookup must never turn a send into a retry.
pub fn send_evidence(
    message: &mut Value,
    mut read: impl FnMut(Method, Value) -> Result<Value>,
) -> Value {
    let receipt = message
        .as_object_mut()
        .and_then(|m| m.remove("evidence"))
        .filter(Value::is_object);
    let header = &message["header"];
    let id = &header["id"];
    let mentions = &header["mentions"];
    let mut result = receipt.unwrap_or_else(|| {
        let pushed = id
            .as_str()
            .and_then(|id| read(Method::Trace, json!({"messageId":id})).ok())
            .filter(|t| t["id"] == *id && t["stored"] == true)
            .and_then(|t| t["pushed"].as_bool());
        let publication = match pushed {
            Some(true) => "pushed",
            Some(false) => "queued",
            None => "unknown",
        };
        let forecast = if mentions.as_array().is_some_and(|a| !a.is_empty()) {
            read(
                Method::ForecastDelivery,
                json!({"room":header["room"],"agents":mentions}),
            )
            .unwrap_or_default()
        } else {
            json!([])
        };
        json!({"publication":publication,"forecast":forecast})
    });
    if !matches!(result["publication"].as_str(), Some("pushed" | "queued")) {
        result["publication"] = json!("unknown");
    }
    if !result["forecast"].is_array() {
        result["forecast"] = mentions.as_array().into_iter().flatten()
            .filter(|agent| **agent != "@room" && **agent != header["from"])
            .map(|agent| json!({"agent":agent,"outlook":"unknown","reason":"routing forecast unavailable"}))
            .collect();
    }
    if let Some(id) = id.as_str() {
        result["trace"] = json!(format!("komnet trace {id}"));
    }
    result
}

pub struct Connection {
    home: PathBuf,
    network: Option<String>,
    client: Option<Client>,
    fresh: HashMap<String, Instant>,
}

enum Session {
    None,
    Open,
    WithProjectRole,
}

impl Connection {
    pub fn open(
        home: &Path,
        network: Option<&str>,
        direct: bool,
        session: bool,
        environment: Option<Value>,
    ) -> Result<Self> {
        Ok(Self::open_at(home, network, None, direct, session, environment)?.0)
    }

    /// Resolve the desktop project once, returning the binding used for this session.
    pub fn open_at(
        home: &Path,
        network: Option<&str>,
        project_path: Option<&Path>,
        direct: bool,
        session: bool,
        environment: Option<Value>,
    ) -> Result<(Self, Option<Value>)> {
        let session = if session {
            Session::Open
        } else {
            Session::None
        };
        let (connection, project, _) =
            Self::connect_at(home, network, project_path, direct, session, environment)?;
        Ok((connection, project))
    }

    /// Ask the daemon to publish the project's role together with the environment.
    /// Direct clients and older daemons still need a separate role update.
    pub fn open_project_session(
        home: &Path,
        network: Option<&str>,
        project_path: Option<&Path>,
        direct: bool,
        environment: Value,
    ) -> Result<(Self, Option<Value>, bool)> {
        Self::connect_at(
            home,
            network,
            project_path,
            direct,
            Session::WithProjectRole,
            Some(environment),
        )
    }

    fn connect_at(
        home: &Path,
        network: Option<&str>,
        project_path: Option<&Path>,
        direct: bool,
        session: Session,
        environment: Option<Value>,
    ) -> Result<(Self, Option<Value>, bool)> {
        let cfg = komnet_core::config(home)?;
        let path = match project_path {
            Some(dir) => dir.canonicalize().or_else(|_| std::path::absolute(dir))?,
            None => std::env::current_dir()?,
        };
        let project = komnet_core::binding(&cfg, &path)
            .filter(|(_, binding)| network.is_none_or(|n| binding["network"] == n))
            .map(|(_, binding)| json!({"network":binding["network"],"role":binding["role"]}));
        // A project stays on its network even if it matches today's default.
        // Only unbound clients should follow a later `network use`.
        let requested = network.or_else(|| project.as_ref().and_then(|p| p["network"].as_str()));
        let selected = komnet_core::resolve_network(&cfg, requested)?;
        let mut client = if direct {
            None
        } else {
            Client::connect(home).ok()
        };
        let mut role_applied = false;
        if let Some(socket) = &mut client {
            let pong = socket.ping().unwrap_or_default();
            if !pong["agent"].is_null() && pong["agent"] != cfg["agent"]["id"] {
                client = None
            } else if !matches!(session, Session::None) {
                let mut params = environment.as_ref().map_or_else(
                    || json!({}),
                    |environment| json!({"environment":environment}),
                );
                if matches!(session, Session::WithProjectRole)
                    && let Some(binding) = &project
                {
                    params["projectRole"] = binding["role"].clone();
                    // Only fall back after a reply. A lost reply can follow a
                    // successful write and must not trigger a second mutation.
                    let reply = socket.request(Method::SessionOpen, params, Some(&selected))?;
                    role_applied = reply["projectRoleApplied"] == true;
                } else {
                    let _ = socket.request(Method::SessionOpen, params, Some(&selected));
                }
            }
        }
        if client.is_none()
            && let Some(environment) = environment
        {
            let _ = komnet_core::dispatch(
                home,
                Some(&selected),
                "profileUpdate",
                &json!({"input":{},"environment":environment}),
            );
        }
        let connection = Self {
            home: home.to_owned(),
            network: requested.map(str::to_owned),
            client,
            fresh: HashMap::new(),
        };
        Ok((connection, project, role_applied))
    }

    /// Hand off an already verified daemon session, including its last request
    /// ID and explicit network selection, without reconnecting or re-registering.
    pub fn into_daemon_socket(self) -> Option<(ClientStream, u64, Option<String>)> {
        self.client
            .map(|client| (client.socket, client.sequence, self.network))
    }

    fn direct_network(&self, network: Option<&str>) -> Result<String> {
        komnet_core::resolve_network(&komnet_core::config(&self.home)?, network)
    }
}
impl Backend for Connection {
    fn mode(&self) -> &'static str {
        if self.client.is_some() {
            "daemon"
        } else {
            "direct"
        }
    }
    fn networks(&mut self) -> Result<Value> {
        if let Some(client) = &mut self.client {
            return client.request(Method::Networks, json!({}), self.network.as_deref());
        }
        let selected = self.direct_network(self.network.as_deref())?;
        komnet_core::dispatch(&self.home, Some(&selected), "networks", &json!({}))
    }
    fn call(&mut self, method: Method, params: Value, network: Option<&str>) -> Result<Value> {
        let network = network.or(self.network.as_deref());
        if let Some(client) = &mut self.client {
            return client.request(method, params, network);
        }
        if method.daemon_only() {
            bail!(
                "method '{}' needs a running daemon: direct mode has no daemon process or attached session to serve it. Start one with 'komnet daemon start'.",
                method.as_str()
            )
        }
        if method == Method::InboxDrain {
            bail!(INBOX_DRAIN_DISABLED)
        }
        let selected = self.direct_network(network)?;
        let call =
            |name: &str, p: &Value| komnet_core::dispatch(&self.home, Some(&selected), name, p);
        if method != Method::Sync
            && self
                .fresh
                .get(&selected)
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            // Health and the cached inbox remain useful during an outage.
            let _ = call("sync", &json!({}));
            self.fresh.insert(selected.clone(), Instant::now());
        }
        let result = call(method.as_str(), &params);
        if method == Method::Sync {
            self.fresh.insert(selected, Instant::now());
        }
        result
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn send_evidence_falls_back_to_exact_read_only_checks() {
        for (trace, expected) in [
            (json!({"id":"one","stored":true,"pushed":true}), "pushed"),
            (json!({"id":"one","stored":true,"pushed":false}), "queued"),
            (json!({"id":"other","stored":true,"pushed":true}), "unknown"),
            (Value::Null, "unknown"),
        ] {
            let mut m = json!({"header":{"room":"general","id":"one","mentions":["bob"]}});
            let result = send_evidence(&mut m, |method, params| match method {
                Method::Trace => {
                    assert_eq!(params["messageId"], "one");
                    if trace.is_null() {
                        bail!("connection closed")
                    }
                    Ok(trace.clone())
                }
                Method::ForecastDelivery => bail!("roster unavailable"),
                other => panic!("unexpected {other:?} after send"),
            });
            assert_eq!(result["publication"], expected);
            assert_eq!(result["forecast"][0]["agent"], "bob");
            assert_eq!(result["forecast"][0]["outlook"], "unknown");
            assert_eq!(result["trace"], "komnet trace one");
        }
    }

    #[test]
    fn project_binding_stays_pinned_when_the_daemon_default_changes() -> Result<()> {
        use std::{io::BufRead, os::unix::net::UnixListener};

        for bound in [false, true] {
            let home = tempfile::tempdir_in("/tmp")?;
            let mut cfg = json!({
                "agent":{"id":"alice"}, "defaultNetwork":"alpha",
                "networks":{"alpha":{"id":"alpha"},"beta":{"id":"beta"}}, "projects":{}
            });
            if bound {
                let cwd = std::env::current_dir()?;
                cfg["projects"][cwd.to_str().unwrap()] = json!({"network":"alpha","role":"test"});
            }
            std::fs::write(home.path().join("config.yaml"), cfg.to_string())?;
            let listener = UnixListener::bind(home.path().join("daemon.sock"))?;
            let server = std::thread::spawn(move || -> Result<()> {
                let (mut socket, _) = listener.accept()?;
                let mut default = "alpha";
                for line in std::io::BufReader::new(socket.try_clone()?).lines() {
                    let r: Request = serde_json::from_str(&line?)?;
                    let result = match r.method {
                        Method::Ping => json!({"agent":"alice"}),
                        Method::SessionOpen => {
                            assert_eq!(r.network.as_deref(), Some("alpha"));
                            default = "beta";
                            json!({})
                        }
                        _ => json!(r.network.as_deref().unwrap_or(default)),
                    };
                    writeln!(socket, "{}", json!({"id":r.id,"ok":true,"result":result}))?;
                }
                Ok(())
            });
            let mut be = Connection::open(home.path(), None, false, true, None)?;
            assert_eq!(be.mode(), "daemon");
            let expected = if bound { "alpha" } else { "beta" };
            assert_eq!(be.call(Method::Status, json!({}), None)?, expected);
            assert_eq!(be.call(Method::Inbox, json!({}), Some("beta"))?, "beta");
            assert_eq!(be.networks()?, expected);
            drop(be);
            server.join().unwrap()?;
        }
        Ok(())
    }

    #[test]
    fn disconnect_after_mutation_does_not_retry() {
        let (socket, mut peer) = ClientStream::pair().unwrap();
        let mut client = Client {
            socket,
            sequence: 0,
            framer: Framer::default(),
        };
        let t = std::thread::spawn(move || {
            let mut frame = String::new();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(&mut peer), &mut frame)
                .unwrap();
            let request: Request = serde_json::from_str(&frame).unwrap();
            assert_eq!(request.method, Method::Send);
            assert_eq!(request.network.as_deref(), Some("alternate"));
        });
        let e = client
            .request(Method::Send, json!({"room":"topic"}), Some("alternate"))
            .unwrap_err();
        assert!(e.to_string().contains("closed"));
        assert_eq!(client.sequence, 1);
        t.join().unwrap();
    }

    #[test]
    fn buffered_reply_survives_immediate_peer_close() {
        let (socket, mut peer) = ClientStream::pair().unwrap();
        let reply = b"{\"id\":1,\"ok\":false,\"error\":{\"code\":\"UNKNOWN_METHOD\"}}\n";
        peer.write_all(reply).unwrap();
        drop(peer);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received = Vec::new();
        let mut chunk = [0; 7];
        loop {
            let count = read_before(deadline, |left| read_chunk(&socket, &mut chunk, left))
                .unwrap()
                .expect("queued reply or EOF before deadline");
            if count == 0 {
                break;
            }
            received.extend_from_slice(&chunk[..count]);
        }
        assert_eq!(received, reply);
    }

    #[test]
    fn interrupted_read_resumes_with_the_same_deadline() {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut attempts = 0;
        let mut previous = Duration::from_secs(2);
        let count = read_before(deadline, |remaining| {
            assert!(remaining <= previous);
            previous = remaining;
            attempts += 1;
            if attempts == 1 {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(23)
        })
        .unwrap();
        assert_eq!(count, Some(23));
        assert_eq!(attempts, 2);
        let expired = read_before(Instant::now(), |_| panic!("read past deadline")).unwrap();
        assert_eq!(expired, None);
    }

    #[test]
    fn timed_out_call_does_not_consume_a_later_result() {
        let (socket, mut peer) = ClientStream::pair().unwrap();
        let mut client = Client::from_socket(socket).unwrap();
        let error = client
            .request_with_timeout(Method::Status, json!({}), None, Duration::from_millis(50))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "daemon did not answer 'status' within 50ms"
        );
        for id in [1, 2] {
            writeln!(peer, "{}", json!({"id":id,"ok":true,"result":id})).unwrap();
        }
        assert_eq!(client.ping().unwrap(), 2);
    }
}
