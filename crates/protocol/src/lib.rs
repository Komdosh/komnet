//! Pure implementation of the Komnet v1 message, path and event contracts.
//! Public values use the same camelCase keys as JSON clients. Only the disk
//! codec flattens events and translates names to snake_case.

mod events;
mod ids;
mod message;
mod ordering;
mod paths;
mod yaml;

pub use events::*;
pub use ids::*;
pub use message::*;
pub use ordering::*;
pub use paths::*;

use anyhow::{Error, Result};
use serde_json::Value;
use std::fmt;

pub const PROTOCOL_VERSION: i64 = 1;
pub const SUPPORTED_PROTOCOL_VERSIONS: &[i64] = &[PROTOCOL_VERSION];
pub fn is_supported_version(v: i64) -> bool {
    SUPPORTED_PROTOCOL_VERSIONS.contains(&v)
}

/// Machine-readable diagnostics used by both the native engine and Node bindings.
#[derive(Debug, Clone)]
pub struct ProtocolError {
    pub code: &'static str,
    pub message: String,
    pub version: Option<i64>,
    pub source: Option<String>,
}

impl ProtocolError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            version: None,
            source: None,
        }
    }

    fn malformed(message: impl Into<String>) -> Self {
        Self::new("MALFORMED_MESSAGE", message)
    }
    fn unsupported(v: i64) -> Self {
        Self {
            version: Some(v),
            ..Self::new(
                "UNSUPPORTED_VERSION",
                format!(
                    "message declares protocol version {v}, which this build cannot read; upgrade komnet"
                ),
            )
        }
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for ProtocolError {}

fn malformed(s: impl Into<String>) -> Error {
    ProtocolError::malformed(s).into()
}

fn required<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| malformed(format!("header field {key} must be a non-empty string")))
}

fn choice<'a>(obj: &'a Value, key: &str, values: &[&str]) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|s| values.contains(s))
        .ok_or_else(|| {
            malformed(format!(
                "header field {key} must be one of: {}",
                values.join(", ")
            ))
        })
}

fn strings(obj: &Value, key: &str) -> Result<Value> {
    match &obj[key] {
        Value::Null => Ok(Value::Array(Vec::new())),
        Value::Array(a) if a.iter().all(Value::is_string) => Ok(obj[key].clone()),
        _ => Err(malformed(format!(
            "header field {key} must be an array of strings"
        ))),
    }
}
