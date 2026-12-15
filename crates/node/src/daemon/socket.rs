//! One reader and writer per JS DaemonClient. A timeout retires only that
//! request ID. Late responses cannot satisfy another call or replay a write.
use anyhow::{Context, Result, bail};
use komnet_daemon::{Framer, Method, RemoteError, Request, encode};
use serde_json::Value;
use std::{collections::HashMap, time::Duration};
#[cfg(unix)]
use tokio::net::UnixStream as Stream;
#[cfg(windows)]
use tokio::net::windows::named_pipe::NamedPipeClient as Stream;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, timeout_at},
};

struct Call {
    request: Request,
    deadline: Instant,
    reply: oneshot::Sender<Value>,
}

pub(super) struct Socket {
    calls: mpsc::Sender<Call>,
    worker: JoinHandle<Result<()>>,
    network: Option<String>,
}

impl Socket {
    pub fn new(stream: Stream, sequence: u64, network: Option<String>) -> Self {
        let (calls, receiver) = mpsc::channel(16);
        Self {
            calls,
            worker: tokio::spawn(serve(stream, receiver, sequence)),
            network,
        }
    }

    pub fn close(&self) {
        // Drops the stream and every outstanding reply sender together.
        self.worker.abort();
    }

    pub async fn request(
        &self,
        method: Method,
        params: Value,
        network: Option<String>,
        timeout_ms: u32,
    ) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.into());
        let (reply, response) = oneshot::channel();
        let request = Request {
            id: 0,
            method,
            params,
            network: network.or_else(|| self.network.clone()),
        };
        let mut frame = timeout_at(deadline, async {
            self.calls
                .send(Call {
                    request,
                    deadline,
                    reply,
                })
                .await
                .ok()?;
            response.await.ok()
        })
        .await
        .with_context(|| {
            format!(
                "daemon did not answer '{}' within {timeout_ms}ms",
                method.as_str()
            )
        })?
        .context("daemon connection closed")?;
        if frame["ok"] == true {
            return Ok(frame["result"].take());
        }
        let error = &frame["error"];
        Err(RemoteError {
            code: error["code"].as_str().unwrap_or_default().into(),
            message: error["message"]
                .as_str()
                .unwrap_or("daemon request failed")
                .into(),
        }
        .into())
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.close();
    }
}

async fn serve(mut stream: Stream, mut calls: mpsc::Receiver<Call>, mut id: u64) -> Result<()> {
    let mut pending = HashMap::<u64, oneshot::Sender<Value>>::new();
    let mut framer = Framer::default();
    let mut bytes = [0; 8192];
    loop {
        tokio::select! {
            call = calls.recv() => {
                let Some(mut call) = call else { return Ok(()) };
                pending.retain(|_, reply| !reply.is_closed());
                if call.reply.is_closed() || Instant::now() >= call.deadline {
                    continue;
                }
                id += 1;
                call.request.id = id;
                let frame = encode(&call.request)?;
                // A failed or partial write ends this stream. Sending another
                // frame could corrupt the previous one.
                timeout_at(call.deadline,stream.write_all(&frame)).await??;
                pending.insert(id,call.reply);
            }
            count = stream.read(&mut bytes) => {
                let count = count?;
                if count == 0 { bail!("daemon connection closed"); }
                for line in framer.push(&bytes[..count])? {
                    let Ok(frame) = serde_json::from_str::<Value>(&line) else { continue };
                    if let Some(reply) = frame["id"].as_u64().and_then(|id| pending.remove(&id)) {
                        let _ = reply.send(frame);
                    }
                }
            }
        }
    }
}
