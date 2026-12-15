use crate::{Framer, INBOX_DRAIN_DISABLED, Method, Request, encode};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::unix::net::UnixStream,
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

pub struct Client {
    socket: UnixStream,
    sequence: u64,
    framer: Framer,
}
impl Client {
    pub fn connect(home: &Path) -> Result<Self> {
        Self::connect_path(&home.join("daemon.sock"))
    }
    pub fn connect_path(path: &Path) -> Result<Self> {
        Self::from_socket(
            UnixStream::connect(path)
                .with_context(|| format!("no komnet daemon at {}", path.display()))?,
        )
    }
    pub fn from_socket(socket: UnixStream) -> Result<Self> {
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
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .with_context(|| {
                    format!(
                        "daemon did not answer '{}' within {}ms",
                        method.as_str(),
                        timeout.as_millis()
                    )
                })?;
            self.socket.set_read_timeout(Some(left))?;
            let count = match self.socket.read(&mut bytes) {
                Ok(count) => count,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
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

pub struct Connection {
    home: PathBuf,
    network: Option<String>,
    client: Option<Client>,
    fresh: HashMap<String, Instant>,
}
impl Connection {
    pub fn open(
        home: &Path,
        network: Option<&str>,
        direct: bool,
        session: bool,
        environment: Option<Value>,
    ) -> Result<Self> {
        let cfg = komnet_core::config(home)?;
        let selected = komnet_core::select_network(home, network)?;
        let requested = if network.is_some() || cfg["defaultNetwork"] != selected {
            Some(selected.clone())
        } else {
            None
        };
        let mut client = if direct {
            None
        } else {
            Client::connect(home).ok()
        };
        if let Some(socket) = &mut client {
            let pong = socket.ping().unwrap_or_default();
            if !pong["agent"].is_null() && pong["agent"] != cfg["agent"]["id"] {
                client = None
            } else if session {
                let params = environment.as_ref().map_or_else(
                    || json!({}),
                    |environment| json!({"environment":environment}),
                );
                let _ = socket.request(Method::SessionOpen, params, Some(&selected));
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
        Ok(Self {
            home: home.to_owned(),
            network: requested,
            client,
            fresh: HashMap::new(),
        })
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
        komnet_core::dispatch(&self.home, self.network.as_deref(), "networks", &json!({}))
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
        let selected = komnet_core::select_network(&self.home, network)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disconnect_after_mutation_does_not_retry() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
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
    fn timed_out_call_does_not_consume_a_later_result() {
        let (socket, mut peer) = UnixStream::pair().unwrap();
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
