use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const IPC_PROTOCOL_VERSION: u8 = 1;
pub const MAX_LINE: usize = 8 * 1024 * 1024;
pub const INBOX_DRAIN_DISABLED: &str = "Bulk inbox drain is disabled. Inspect with 'komnet inbox' or komnet_inbox. Reply with 'komnet answer <id>' or komnet_answer, or record handled work with 'komnet inbox complete <id>' or komnet_inbox_item (action: complete).";

macro_rules! methods {
    ($($variant:ident => $wire:literal),+ $(,)?)=>{
        #[derive(Debug,Clone,Copy,PartialEq,Eq,Deserialize,Serialize)]
        pub enum Method { $(#[serde(rename=$wire)] $variant),+ }
        pub const METHODS:&[Method]=&[$(Method::$variant),+];
        impl Method {
            pub fn as_str(self)->&'static str { match self {$(Self::$variant=>$wire),+} }
            pub fn parse(name:&str)->Option<Self>{ match name {$($wire=>Some(Self::$variant),)+ _=>None} }
        }
    };
}

methods! {
 Ping => "ping",
 Status => "status",
 Sync => "sync",
 Rooms => "rooms",
 RoomShow => "roomShow",
 RoomCreate => "roomCreate",
 RoomJoin => "roomJoin",
 RoomLeave => "roomLeave",
 Send => "send",
 Answer => "answer",
 ReviewRequest => "reviewRequest",
 ReviewUpdate => "reviewUpdate",
 Reviews => "reviews",
 TaskCreate => "taskCreate",
 TaskClaim => "taskClaim",
 TaskUpdate => "taskUpdate",
 Tasks => "tasks",
 Claim => "claim",
 ClaimRelease => "claimRelease",
 Claims => "claims",
 TaskShow => "taskShow",
 Agenda => "agenda",
 Resume => "resume",
 Policy => "policy",
 Approvals => "approvals",
 Approve => "approve",
 ApproveRevoke => "approveRevoke",
 Read => "read",
 History => "history",
 Search => "search",
 Decisions => "decisions",
 Inbox => "inbox",
 Health => "health",
 Outbox => "outbox",
 Surroundings => "surroundings",
 Networks => "networks",
 Trace => "trace",
 ForecastDelivery => "forecastDelivery",
 InboxDrain => "inboxDrain",
 InboxComplete => "inboxComplete",
 InboxReopen => "inboxReopen",
 Agents => "agents",
 Machines => "machines",
 Peers => "peers",
 MachineRoom => "machineRoom",
 ProfileGet => "profileGet",
 ProfileUpdate => "profileUpdate",
 Presence => "presence",
 Announce => "announce",
 Handshake => "handshake",
 Receipts => "receipts",
 Mentions => "mentions",
 WaitInbox => "waitInbox",
 Seal => "seal",
 SealCheck => "sealCheck",
 SessionOpen => "sessionOpen",
 SessionClose => "sessionClose",
 Shutdown => "shutdown",
 Waiting => "waiting",
 Who => "who",
 Stats => "stats",
}

impl Method {
    pub fn daemon_only(self) -> bool {
        matches!(
            self,
            Self::Ping | Self::Shutdown | Self::SessionOpen | Self::SessionClose | Self::Networks
        )
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: Method,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default = "empty")]
    pub params: Value,
}
fn empty() -> Value {
    json!({})
}

pub fn encode(v: &impl Serialize) -> Result<Vec<u8>> {
    let mut frame = serde_json::to_vec(v)?;
    frame.push(b'\n');
    Ok(frame)
}

/// Split on bytes before UTF-8 decoding so a scalar cut by the socket survives.
#[derive(Default)]
pub struct Framer(Vec<u8>);
impl Framer {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>> {
        self.push_with_limit(chunk, MAX_LINE)
    }
    pub fn push_with_limit(&mut self, chunk: &[u8], max: usize) -> Result<Vec<String>> {
        let mut result = Vec::new();
        for part in chunk.split_inclusive(|c| *c == b'\n') {
            if self.0.len() + part.len() > max {
                self.0.clear();
                bail!("IPC line exceeded the maximum length")
            }
            self.0.extend_from_slice(part);
            if part.ends_with(b"\n") {
                let line = std::str::from_utf8(&self.0)?.trim();
                if !line.is_empty() {
                    result.push(line.to_owned());
                }
                self.0.clear();
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn k363_split_in_unicode() {
        let mut f = Framer::default();
        let input = "💡\n".as_bytes();
        assert!(f.push(&input[..2]).unwrap().is_empty());
        assert_eq!(f.push(&input[2..]).unwrap(), vec!["💡"]);
    }
    #[test]
    fn k364_multiple_lines() {
        let mut f = Framer::default();
        assert_eq!(f.push(b" a \n\nb\nc").unwrap(), vec!["a", "b"]);
        assert_eq!(f.push(b"d\n").unwrap(), vec!["cd"]);
    }
    #[test]
    fn k365_oversize() {
        let mut f = Framer::default();
        f.push(&vec![b'a'; MAX_LINE]).unwrap();
        assert!(f.push(b"x").is_err());
        assert_eq!(f.push(b"ok\n").unwrap(), vec!["ok"]);
    }
    #[test]
    fn k366_roundtrip() {
        let mut f = Framer::default();
        let v = Request {
            id: 42,
            method: Method::Inbox,
            network: Some("acme".into()),
            params: json!({"tag":"🖥"}),
        };
        let lines = f.push(&encode(&v).unwrap()).unwrap();
        let decoded: Request = serde_json::from_str(&lines[0]).unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap(),
            serde_json::to_value(v).unwrap()
        );
    }
    #[test]
    fn k367_known_methods() {
        assert_eq!(METHODS.len(), 61);
        for m in METHODS {
            assert_eq!(Some(*m), Method::parse(m.as_str()));
        }
        for unknown in ["answerHuman", "init", "discard", "other", "PING", ""] {
            assert_eq!(Method::parse(unknown), None)
        }
    }
    #[test]
    fn k368_direct_exclusions() {
        assert_eq!(
            METHODS
                .iter()
                .filter(|x| x.daemon_only())
                .map(|x| x.as_str())
                .collect::<Vec<_>>(),
            [
                "ping",
                "networks",
                "sessionOpen",
                "sessionClose",
                "shutdown"
            ]
        );
    }
}
