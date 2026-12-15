use napi_derive::napi;
use std::path::Path;

/// Keep the packaged executable for self-launch. The host process is Node.
#[napi]
pub async fn cli_run(args: Vec<String>, binary: String) -> napi::Result<i32> {
    tokio::task::spawn_blocking(move || {
        komnet_cli::run_with_binary(&args, Some(Path::new(&binary)))
    })
    .await
    .map_err(|e| napi::Error::from_reason(e.to_string()))
}
