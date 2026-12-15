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
