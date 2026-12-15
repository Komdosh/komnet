//! Node-API transport. Errors carry their domain code across the native ABI.
use anyhow::{Result, bail};
use napi_derive::napi;
use serde_json::{Value as V, json};

pub mod cli;
pub mod core_api;
pub mod daemon;
pub mod mcp;
mod protocol;

fn encode(result: Result<V>) -> V {
    match result {
        Ok(value) => json!({"value":value}),
        Err(error) => {
            let mut out =
                json!({"code":komnet_core::error_code(&error),"message":error.to_string()});
            if let Some(detail) = error.downcast_ref::<komnet_core::DetailedFailure>()
                && let Some(data) = detail.1.as_object()
            {
                out.as_object_mut().unwrap().extend(data.clone());
            }
            if let Some(e) = error.downcast_ref::<komnet_protocol::ProtocolError>() {
                if let Some(v) = e.version {
                    out["version"] = json!(v);
                }
                if let Some(s) = &e.source {
                    out["source"] = json!(s);
                }
            }
            json!({"error":out})
        }
    }
}
fn run(package: &str, name: &str, args: &[V]) -> Result<V> {
    match package {
        "protocol" => protocol::invoke(name, args),
        "core" if name.starts_with("git.") => komnet_core::git_api::invoke(name, args),
        "core" => core_api::invoke(name, args),
        _ => bail!("unknown package {package}"),
    }
}

#[napi]
pub fn invoke(package: String, name: String, args: String) -> V {
    encode(
        serde_json::from_str::<Vec<V>>(&args)
            .map_err(Into::into)
            .and_then(|values| run(&package, &name, &values)),
    )
}

#[napi]
pub async fn invoke_async(package: String, name: String, args: String) -> napi::Result<V> {
    tokio::task::spawn_blocking(move || invoke(package, name, args))
        .await
        .map_err(|e| napi::Error::from_reason(e.to_string()))
}
