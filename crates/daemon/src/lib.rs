//! Shared request model and daemon-or-direct backend for native clients.
mod protocol;
pub use protocol::*;
mod backend;
mod cadence;
pub use backend::*;
pub use cadence::*;
pub mod notify;
mod server;
pub use server::*;
pub mod supervisor;

#[cfg(windows)]
pub mod windows;

#[cfg(unix)]
pub fn shutdown_signals()
-> std::io::Result<(tokio::signal::unix::Signal, tokio::signal::unix::Signal)> {
    use tokio::signal::unix::{SignalKind, signal};
    Ok((
        signal(SignalKind::terminate())?,
        signal(SignalKind::interrupt())?,
    ))
}

#[cfg(windows)]
pub fn shutdown_signals() -> std::io::Result<(
    tokio::signal::windows::CtrlBreak,
    tokio::signal::windows::CtrlC,
)> {
    use tokio::signal::windows::{ctrl_break, ctrl_c};
    Ok((ctrl_break()?, ctrl_c()?))
}

fn private_file() -> std::fs::OpenOptions {
    let options = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = options;
        options.mode(0o600);
        options
    }
    #[cfg(windows)]
    options
}
