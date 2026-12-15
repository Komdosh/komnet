use super::*;
use anyhow::Context;
use komnet_daemon::{Cadence, CadencePolicy};
use std::sync::Mutex;

#[napi]
pub struct StateHandle(Mutex<Option<komnet_core::api::State>>);
#[napi]
impl StateHandle {
    #[napi(constructor)]
    pub fn new(path: String) -> napi::Result<Self> {
        let state = komnet_core::api::State::open(std::path::Path::new(&path))
            .map_err(|e| napi::Error::from_reason(e.to_string()))?;
        Ok(Self(Mutex::new(Some(state))))
    }
    #[napi]
    pub fn request(&self, method: String, args: String) -> V {
        encode(self.query(&method, &args))
    }
    fn query(&self, method: &str, args: &str) -> Result<V> {
        let mut guard = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("state lock failed"))?;
        if method == "close" {
            guard.take();
            return Ok(V::Null);
        }
        guard
            .as_ref()
            .context("state database is closed")?
            .invoke(method, &serde_json::from_str::<Vec<V>>(args)?)
    }
}

pub fn invoke(name: &str, args: &[V]) -> Result<V> {
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| args.get(i).unwrap_or(&V::Null));
    if name == "steadyPollDelay" {
        return Ok(json!(CadencePolicy::steady_delay(
            a.as_u64().unwrap_or_default(),
            b.as_f64().unwrap_or(0.2),
            c.as_f64().unwrap_or_default()
        )));
    }
    if !matches!(
        name,
        "nextState" | "failureBackoff" | "intervalFor" | "nextDelay"
    ) {
        return komnet_core::api::invoke(name, args);
    }
    let policy: CadencePolicy = if b.is_object() {
        serde_json::from_value(b.clone())?
    } else {
        CadencePolicy::default()
    };
    let age = a["lastActivityAt"]
        .as_i64()
        .map(|t| (a["now"].as_i64().unwrap_or_default() - t).max(0) as u64)
        .unwrap_or(u64::MAX);
    let state = policy.pick(
        age,
        a["hasPendingHumanDecision"] == true,
        a["sessionLive"] == true,
        a["online"] == true,
        a["suspended"] == true,
    );
    let count = |v: &V| v.as_u64().unwrap_or_default().min(u32::MAX as u64) as u32;
    Ok(match name {
        "nextState" => json!(state.as_str()),
        "intervalFor" => json!(policy.interval(match a.as_str() {
            Some("hot") => Cadence::Hot,
            Some("warm") => Cadence::Warm,
            Some("cool") => Cadence::Cool,
            Some("idle") => Cadence::Idle,
            _ => Cadence::Paused,
        })),
        "failureBackoff" => json!(policy.backoff_ms(count(a), c.as_f64().unwrap_or_default())),
        _ => json!(policy.delay_ms(state, count(c), d.as_f64().unwrap_or_default())),
    })
}

type Runner = napi::threadsafe_function::ThreadsafeFunction<
    String,
    napi::bindgen_prelude::Promise<String>,
    String,
    napi::Status,
    false,
>;

#[napi]
pub async fn invoke_network(name: String, args: String, runner: Runner) -> napi::Result<V> {
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let callback =
            move |cwd: &std::path::Path, args: &[&str], timeout: u64, operation: &V| -> Result<String> {
                let input = json!({"args":args,"options":{"cwd":cwd,"timeoutMs":timeout},"operation":operation});
                let response = runtime
                    .block_on(async { runner.call_async_catch(input.to_string()).await?.await })
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                let reply: V = serde_json::from_str(&response)?;
                if let Some(message) = reply["error"].as_str() {
                    bail!("{message}");
                }
                if reply["rejected"] == true {
                    bail!("non-fast-forward: compare and swap lost");
                }
                Ok(reply["stdout"]
                    .as_str()
                    .context("missing GitRunner output")?
                    .to_owned())
            };
        komnet_core::api::with_git_runner(Box::new(callback), || {
            crate::invoke("core".to_owned(), name, args)
        })
    })
    .await
    .map_err(|e| napi::Error::from_reason(e.to_string()))
}
