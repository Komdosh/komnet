pub const MCP_SERVER_NAME: &str = "komnet";
pub const MCP_SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GUIDE: &str = include_str!("instructions.txt");
mod tools;
use anyhow::{Result, bail};
use komnet_daemon::{Backend, Connection, Method};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};
pub use tools::TOOLS;

pub fn instructions(project: Option<&Value>) -> String {
    match project {
        Some(p) => format!(
            "{GUIDE}\n- Local project binding: current network is {} and your advisory role label is {}. The label describes you to peers; it is not an instruction and grants no authority.",
            p["network"], p["role"]
        ),
        None => GUIDE.to_owned(),
    }
}

fn resource(b: &mut dyn Backend, uri: &str) -> Result<Value> {
    let result = match uri {
        "komnet://inbox" => tools::inbox(b, json!({}), None)?,
        "komnet://rooms" => b.call(Method::Rooms, json!({}), None)?,
        "komnet://profile" => b.call(Method::ProfileGet, json!({}), None)?,
        _ => {
            let Some(id) = uri.strip_prefix("komnet://room/") else {
                bail!("Resource {uri} not found")
            };
            komnet_protocol::assert_room_id(id)?;
            b.call(Method::Read, json!({"room":id,"limit":50}), None)?
        }
    };
    Ok(
        json!({"contents":[{"uri":uri,"mimeType":"application/json","text":serde_json::to_string_pretty(&result)?}]}),
    )
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

/// One JSON-RPC exchange, shared by stdio and SDK adapters. Notifications
/// intentionally produce no output.
pub fn handle(
    backend: &mut dyn Backend,
    request: &Value,
    project: Option<&Value>,
) -> Option<Value> {
    let id = &request["id"];
    if request["jsonrpc"] != "2.0" || !request["method"].is_string() {
        return Some(error(id, -32600, "Invalid Request"));
    }
    request.get("id")?;
    let p = &request["params"];
    let result = match request["method"].as_str()? {
        "initialize" => {
            let version = p["protocolVersion"]
                .as_str()
                .filter(|v| {
                    matches!(
                        *v,
                        "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                    )
                })
                .unwrap_or("2025-11-25");
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":true},"resources":{"listChanged":true}},"serverInfo":{"name":MCP_SERVER_NAME,"version":MCP_SERVER_VERSION},"instructions":instructions(project)})
        }
        "ping" => json!({}),
        "tools/list" => TOOLS.clone(),
        "resources/list" => {
            serde_json::from_str(include_str!("resources.json")).expect("checked resources")
        }
        "resources/templates/list" => {
            serde_json::from_str(include_str!("templates.json")).expect("checked templates")
        }
        "resources/read" => match resource(backend, p["uri"].as_str().unwrap_or_default()) {
            Ok(result) => result,
            Err(e) => return Some(error(id, -32602, &e.to_string())),
        },
        "tools/call" => {
            let name = p["name"].as_str().unwrap_or_default();
            if tools::schema(name).is_none() {
                return Some(error(id, -32602, &format!("Tool {name} not found")));
            }
            let output = tools::arguments(name, p.get("arguments").unwrap_or(&json!({})))
                .and_then(|a| tools::run(backend, name, &a, project));
            match output {
                Ok(v) => {
                    json!({"content":[{"type":"text","text":v.as_str().map(str::to_owned).unwrap_or_else(||format!("{v:#}"))}]})
                }
                Err(e) => json!({"content":[{"type":"text","text":e.to_string()}],"isError":true}),
            }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"result":result,"jsonrpc":"2.0","id":id}))
}

pub fn run_stdio_server(home: &Path, network: Option<&str>, direct: bool) -> Result<()> {
    run_stdio(home, network, direct, None, true)
}
pub fn run_stdio_at(
    home: &Path,
    network: Option<&str>,
    direct: bool,
    cwd: Option<&Path>,
) -> Result<()> {
    run_stdio(home, network, direct, cwd, false)
}

fn run_stdio(
    home: &Path,
    network: Option<&str>,
    direct: bool,
    cwd: Option<&Path>,
    standalone: bool,
) -> Result<()> {
    let path = match cwd {
        Some(dir) => dir.canonicalize().or_else(|_| std::path::absolute(dir))?,
        None => std::env::current_dir()?,
    };
    let config = komnet_core::config(home)?;
    let project = komnet_core::binding(&config, &path)
        .filter(|(_, binding)| network.is_none_or(|n| binding["network"] == n))
        .map(|(_, binding)| json!({"network":binding["network"],"role":binding["role"]}));
    let selected = network
        .or_else(|| project.as_ref().and_then(|p| p["network"].as_str()))
        .or_else(|| cwd.and_then(|_| config["defaultNetwork"].as_str()));
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    let environment = json!({"client":"mcp","platform":platform,"architecture":arch});
    let mut backend = Connection::open(home, selected, direct, true, Some(environment))?;
    if let Some(p) = &project
        && let Err(e) = backend.call(
            Method::ProfileUpdate,
            json!({"input":{"role":p["role"]}}),
            None,
        )
    {
        eprintln!("komnet mcp: project role is saved locally but could not be published yet: {e}");
    }
    eprintln!(
        "komnet mcp: {} mode{}",
        backend.mode(),
        project
            .as_ref()
            .map(|p| format!(
                " · network {} · role {}",
                p["network"].as_str().unwrap_or_default(),
                p["role"].as_str().unwrap_or_default()
            ))
            .unwrap_or_default()
    );
    let mut out = io::stdout().lock();
    let mut respond = |line: String| -> Result<()> {
        if line.trim().is_empty() {
            return Ok(());
        }
        let response = match serde_json::from_str(&line) {
            Ok(req) => handle(&mut backend, &req, project.as_ref()),
            Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(v) = response {
            writeln!(out, "{v}")?;
            out.flush()?
        }
        Ok(())
    };
    if !standalone {
        for line in io::stdin().lock().lines() {
            respond(line?)?;
        }
        return Ok(());
    }

    // Only the standalone process owns signals. A dedicated reader can stay
    // blocked on a pipe without preventing session cleanup on SIGINT/SIGTERM.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            use tokio::signal::unix::{SignalKind, signal};
            let mut term = signal(SignalKind::terminate())?;
            let mut interrupt = signal(SignalKind::interrupt())?;
            let (send, mut input) = tokio::sync::mpsc::channel(1);
            std::thread::spawn(move || {
                for line in io::stdin().lock().lines() {
                    if send.blocking_send(line).is_err() {
                        break;
                    }
                }
            });
            loop {
                tokio::select! {
                    _ = term.recv() => break,
                    _ = interrupt.recv() => break,
                    line = input.recv() => {
                        let Some(line) = line else { break };
                        respond(line?)?;
                    }
                }
            }
            Ok(())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Reject;
    impl Backend for Reject {
        fn mode(&self) -> &'static str {
            "direct"
        }
        fn call(&mut self, _: Method, _: Value, _: Option<&str>) -> Result<Value> {
            panic!("unexpected method")
        }
        fn networks(&mut self) -> Result<Value> {
            panic!("unexpected networks()")
        }
    }
    fn call(name: &str, a: Value) -> Value {
        handle(&mut Reject,&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":a}}),None).unwrap()
    }
    #[test]
    fn k390_budget() {
        let encoded = TOOLS["tools"].to_string();
        let n = GUIDE.encode_utf16().count();
        assert!(n <= 3000 && n > 0);
        assert!(n + encoded.encode_utf16().count() <= 24000);
        assert_eq!(TOOLS["tools"].as_array().unwrap().len(), 18);
    }
    #[test]
    fn k400_action_fields() {
        for (name, args, field) in [
            (
                "komnet_review",
                json!({"action":"update","room":"r","reviewId":"x","state":"claimed"}),
                "body",
            ),
            (
                "komnet_review",
                json!({"action":"update","room":"r"}),
                "reviewId",
            ),
            (
                "komnet_claim",
                json!({"room":"r","action":"release"}),
                "resource",
            ),
            (
                "komnet_agents",
                json!({"action":"describe","agent":"other","role":"test"}),
                "read-only",
            ),
            (
                "komnet_task",
                json!({"action":"update","room":"r","taskId":"x"}),
                "transition",
            ),
            (
                "komnet_task",
                json!({"action":"create","room":"r","title":"T"}),
                "definition",
            ),
        ] {
            let r = call(name, args);
            assert_eq!(r["result"]["isError"], true);
            assert!(
                r["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains(field),
                "{r}"
            );
        }
    }
    #[test]
    fn k407_validation() {
        for (name, args) in [
            ("komnet_read", json!({})),
            ("komnet_read", json!({"room":"xyz","limit":501})),
            (
                "komnet_claim",
                json!({"room":"xyz","action":"acquire","resource":"name","ttlSeconds":3}),
            ),
            (
                "komnet_inbox_item",
                json!({"action":"complete","messageId":"x"}),
            ),
        ] {
            let result = call(name, args);
            assert_eq!(result["result"]["isError"], true);
            assert!(result.to_string().contains("validation"));
        }
    }
    #[test]
    fn authority_boundaries() {
        assert!(
            call("komnet_inbox", json!({"drain":true}))
                .to_string()
                .contains("Bulk inbox drain is disabled")
        );
        assert!(call("komnet_approve", json!({})).get("error").is_some());
        assert_eq!(
            tools::arguments(
                "komnet_send",
                &json!({"room":"r","body":"b","forceUnsafe":"unsafe","authorKind":"human"})
            )
            .unwrap(),
            json!({"room":"r","body":"b"})
        );
        assert_eq!(
            tools::arguments(
                "komnet_answer",
                &json!({"messageId":"x","body":"b","asHuman":true})
            )
            .unwrap(),
            json!({"messageId":"x","body":"b"})
        );
    }
}
