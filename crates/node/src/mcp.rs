//! Drive the same synchronous tool handler when the npm host supplies an
//! asynchronous backend. Each pass consumes completed results in order and
//! yields only the next missing operation. Completed writes are never reissued.
use anyhow::{Result, bail};
use komnet_daemon::{Backend, Method};
use napi_derive::napi;
use serde_json::{Value as V, json};

struct Adapter<'a> {
    mode: &'a str,
    completed: std::slice::Iter<'a, V>,
    next: Option<V>,
}
impl Backend for Adapter<'_> {
    fn mode(&self) -> &'static str {
        if self.mode == "daemon" {
            "daemon"
        } else {
            "direct"
        }
    }
    fn networks(&mut self) -> Result<V> {
        self.call(Method::Networks, json!({}), None)
    }
    fn call(&mut self, method: Method, params: V, network: Option<&str>) -> Result<V> {
        if let Some(done) = self.completed.next() {
            if let Some(error) = done["error"].as_str() {
                bail!("{error}")
            }
            return Ok(done["value"].clone());
        }
        self.next.get_or_insert_with(
            || json!({"method":method.as_str(),"params":params,"network":network}),
        );
        bail!("waiting for the supplied backend")
    }
}
#[napi]
pub fn mcp_next(frame: String) -> napi::Result<V> {
    let frame: V =
        serde_json::from_str(&frame).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    let mut backend = Adapter {
        mode: frame["mode"].as_str().unwrap_or("direct"),
        completed: frame["completed"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter(),
        next: None,
    };
    let response = komnet_mcp::handle(&mut backend, &frame["request"], frame.get("project"));
    Ok(if let Some(call) = backend.next {
        json!({"call":call})
    } else {
        json!({"response":response})
    })
}
#[napi]
pub async fn mcp_stdio(options: String) -> napi::Result<()> {
    tokio::task::spawn_blocking(move || -> Result<()> {
        let opts: V = serde_json::from_str(&options)?;
        let project = opts["projectPath"].as_str().map(std::path::Path::new);
        komnet_mcp::run_stdio_at(
            &komnet_core::home(),
            opts["network"].as_str(),
            opts["direct"] == true,
            project,
        )
    })
    .await
    .map_err(|e| napi::Error::from_reason(e.to_string()))?
    .map_err(|e| napi::Error::from_reason(e.to_string()))
}
