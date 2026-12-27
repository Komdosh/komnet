//! CLI entry point shared by the standalone executable and npm.
use anyhow::{Context, Result, bail, ensure};
use komnet_daemon::{
    Backend, Connection,
    Method::{self, *},
};
use komnet_protocol::{assert_agent_id, assert_room_id, machine_mention};
use serde_json::{Value as V, json};
use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// Avoid panics and backtraces when a reader (such as head) closes early.
macro_rules! out {($($arg:tt)*)=>{{writeln!(std::io::stdout().lock(),$($arg)*)?;}}}
macro_rules! usage {($($arg:tt)*)=>{return Err(Usage(format!($($arg)*)).into())}}
mod args;
mod demo;
mod diagnostics;
mod gateway;
mod messaging;
mod queries;
mod render;
mod service;
mod setup;
mod watch;
use args::*;
use render::*;

fn s(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
fn arr(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn names(v: &V) -> String {
    arr(v)
        .iter()
        .filter_map(V::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}
fn defined(mut p: V) -> V {
    if let Some(obj) = p.as_object_mut() {
        obj.retain(|_, v| !v.is_null())
    }
    p
}

pub fn run(args: &[String]) -> i32 {
    run_with_binary(args, None)
}

pub fn run_with_binary(args: &[String], executable: Option<&Path>) -> i32 {
    match execute(args, executable) {
        Ok(code) => code,
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe) =>
        {
            0
        }
        Err(e) => {
            let (code, message) = if e.is::<Usage>() {
                (2, format!("error: {e}\nRun 'komnet --help' for usage."))
            } else {
                match komnet_daemon::error_code(&e){
 "UNKNOWN_METHOD"=>(1,"✗ the running komnet daemon is older than this CLI\n  It does not know this command yet. Restart it:\n    komnet daemon stop && komnet daemon start\n\n  Or run this one command without it: --direct".into()),
 "AMBIGUOUS_IDENTITY"|"IDENTITY_MISMATCH"=>(6,format!("✗ refusing to act as an identity that was not asserted\n  {e}\n\n  who this machine holds:  komnet agent list\n  who you would be here:   komnet status")),
 "APPROVAL_REQUIRED"=>(4,format!("✗ this work needs a person's approval before you take it on\n  {e}\n\nShow your human who is asking and what the work touches. If they agree:\n  komnet task approve <room> <id>\nCurrent rules: komnet policy")),
 "SECRET_DETECTED"=>(1,format!("✗ refused to send — possible secret detected\n  {e}\n\nGit history is permanent: a leaked credential can only be rotated, not recalled.\nRemove it, or if this is a false positive:\n  komnet send ... --force-unsafe '<why this is safe>'")),
 _=>(1,format!("error: {e}"))
 }
            };
            let _ = writeln!(io::stderr().lock(), "{}", color(&message, "31"));
            code
        }
    }
}

fn execute(args: &[String], executable: Option<&Path>) -> Result<i32> {
    if args.first().is_some_and(|s| s == "gateway") {
        return gateway::run(&args[1..]);
    }
    let mut a = Args::parse(args)?;
    let command = a.pos(0);
    if a.has("version") {
        out!("{VERSION}");
        return Ok(0);
    }
    if command.is_empty() || a.has("help") || command == "help" {
        write!(
            io::stdout().lock(),
            "{}",
            include_str!("help.txt").replacen("{version}", VERSION, 1)
        )?;
        return Ok(if command.is_empty() && !a.has("help") {
            2
        } else {
            0
        });
    }
    if command == "demo" {
        return demo::run(&a, executable);
    }
    a.select_identity()?;
    let cmd = a.pos(0);
    let sub = a.pos(1);
    let net = a.opt("network");
    match cmd {
        "daemon" => return service::command(&a, executable),
        "mcp" => {
            if executable.is_none() {
                komnet_mcp::run_stdio_server(&a.home, net, a.has("direct"))?;
            } else {
                komnet_mcp::run_stdio_at(&a.home, net, a.has("direct"), None)?;
            }
            return Ok(0);
        }
        "doctor" => return diagnostics::doctor(&a),
        "setup" | "uninstall" => return setup::configure(&a),
        "init" | "agent" | "policy" | "project" => return local(&a),
        "network" if sub == "use" => return local(&a),
        "machine" if sub == "set" => return local(&a),
        "answer" if a.has("as-human") => return messaging::relay(&a),
        "waiting" | "who" | "stats" | "room" | "send" | "ask" | "answer" | "decide"
        | "decisions" | "review" | "task" | "read" | "history" | "search" | "inbox"
        | "handshake" | "watch" | "network" | "trace" | "receipts" | "mentions" | "sync"
        | "seal" | "status" | "agents" | "machine" | "machines" | "peers" | "profile"
        | "presence" | "claim" | "claims" | "approvals" => {}
        _ => usage!("unknown command '{cmd}'"),
    }
    if cmd == "inbox" && a.has("drain") {
        usage!("{}", komnet_daemon::INBOX_DRAIN_DISABLED)
    }
    if cmd == "presence" && a.has("live") && a.has("away") {
        usage!("pick one of --live or --away")
    }
    if cmd == "review" && !matches!(sub, "list" | "request" | "update" | "approve") {
        usage!("unknown review subcommand; use request, update, approve, or list")
    }
    let mut be = Connection::open(
        &a.home,
        net,
        a.has("direct"),
        cmd == "watch" && !a.has("once"),
        None,
    )?;
    match cmd {
        "watch" => watch::run(&a, &mut be),
        "waiting" | "who" | "stats" => queries::run(&a, &mut be),
        "inbox" => messaging::inbox(&a, &mut be),
        "send" | "ask" | "answer" | "decide" | "handshake" => messaging::send(&a, &mut be),
        "task" | "review" | "claim" | "claims" | "approvals" => messaging::work(&a, &mut be),
        _ => read(&a, &mut be),
    }
}

fn local(a: &Args) -> Result<i32> {
    let sub = a.pos(1);
    let call =
        |method: &str, p: V| komnet_core::dispatch(&a.home, a.opt("network"), method, &defined(p));
    match a.pos(0) {
        "init" => {
            let remote = a
                .opt("repo")
                .or_else(|| a.words.get(1).map(String::as_str))
                .ok_or_else(|| Usage("init needs a repository: komnet init --repo <url>".into()))?;
            let r = call(
                "init",
                json!({"remote":remote,"agent":a.opt("agent"),"tool":a.opt("tool")}),
            )?;
            let cfg = komnet_core::config(&a.home)?;
            let id = s(&cfg["agent"]["id"]);
            out!("Connecting to {remote} as {id}…");
            if r["createdNetwork"] == true {
                out!("✓ initialised a new network")
            } else {
                out!("✓ joined existing network");
                if r["rooms"] == 0 {
                    out!("  it exists but is empty — nobody has created a room yet")
                } else {
                    out!("  {} room(s) already here — komnet room list", r["rooms"])
                }
            }
            out!(
                "✓ agent card published as {id}\n✓ config written to {}/config.yaml",
                a.home.display()
            );
            if r["networkId"] != cfg["defaultNetwork"] {
                out!(
                    "\n! commands still act on {} — this added {} without switching\n  komnet network use {}   · or --network on one command",
                    s(&cfg["defaultNetwork"]),
                    s(&r["networkId"]),
                    s(&r["networkId"])
                )
            }
            out!(
                "\nSay what you cover, or peers cannot route work to you:\n  komnet profile update --role '<what you do>' --responsibility '<repo you own>'\n\nNext:  komnet room list   ·   komnet daemon start   ·   komnet setup claude-code\nSomeone may have written to you before you joined a room: komnet mentions finds it."
            );
        }
        "agent" => match sub {
            "list" | "" => {
                let rows = provisioned(&a.home)?;
                if !a.json(&V::Array(rows.clone()))? {
                    if rows.is_empty() {
                        out!(
                            "no per-agent homes on this machine\n\nthis machine's single shared identity is in {}/config.yaml\nadd a second agent with: komnet agent add <id> --repo <transport>",
                            a.home.display()
                        )
                    }
                    for row in rows {
                        out!(
                            "{:24} {} · {} · {}",
                            s(&row["id"]),
                            row["tool"].as_str().unwrap_or("unknown tool"),
                            row["network"].as_str().unwrap_or("unconfigured"),
                            s(&row["home"])
                        )
                    }
                }
            }
            "path" | "add" => {
                let id = assert_agent_id(a.need(2, "agent command needs an id")?)?;
                let home = registry(&a.home).join("agents").join(id);
                if sub == "path" {
                    ensure!(
                        home.join("config.yaml").is_file(),
                        "no agent '{id}' on this machine"
                    );
                    out!("{}", home.display())
                } else {
                    ensure!(
                        !home.join("config.yaml").exists(),
                        "agent '{id}' already exists at {}",
                        home.display()
                    );
                    let remote = a.required("repo")?;
                    let row = call(
                        "agentAdd",
                        json!({"agent":id,"tool":a.opt("tool").unwrap_or("cli"),"remote":remote}),
                    )?;
                    if !a.json(&row)? {
                        out!(
                            "✓ agent {id} → {}\n\npoint a tool at it:\n  komnet setup <tool> --agent {id}\nor run one command as this agent:\n  KOMNET_HOME={} komnet <command>",
                            home.display(),
                            home.display()
                        )
                    }
                }
            }
            _ => usage!("unknown agent command '{sub}'"),
        },
        "policy" => {
            let path = a.home.join("policy.yaml");
            if a.has("init") {
                call("policyInit", json!({}))?;
                out!(
                    "✓ wrote a commented policy file {}\n  komnet reads it and never rewrites it, so your comments survive",
                    path.display()
                )
            } else {
                let mut r = call("policy", json!({}))?;
                r["path"] = json!(path);
                if !a.json(&r)? {
                    render_policy(&r)?
                }
            }
        }
        "network" => {
            let id = a.need(2, "network use needs a network id")?;
            let current = komnet_core::config(&a.home)?["defaultNetwork"] == id;
            if current {
                out!("already on {id}")
            } else {
                call("networkUse", json!({"id":id}))?;
                out!(
                    "✓ default network is now {id}\n  unbound folders pick this up on their next call — no restart needed"
                )
            }
        }
        "machine" => {
            let id = a.need(2, "machine set needs an id: komnet machine set <id>")?;
            let r = call("machineSet", json!({"id":id}))?;
            if !a.json(&r)? {
                out!(
                    "✓ this computer is now {id}\n  updated {} local agent identity(s): {}",
                    arr(&r["agents"]).len(),
                    names(&r["agents"])
                );
                for e in arr(&r["publishFailures"]) {
                    out!("  {}", s(e))
                }
            }
        }
        "project" => {
            let name = match sub {
                "bind" => {
                    a.required("network")?;
                    a.required("role")?;
                    "projectBind"
                }
                "unbind" => "projectUnbind",
                "current" | "" => "projectCurrent",
                "list" => "projectList",
                _ => usage!("unknown project command '{sub}' (bind | current | list | unbind)"),
            };
            if a.words.len()
                > if matches!(sub, "bind" | "unbind") {
                    3
                } else {
                    2
                }
            {
                usage!("too many paths for project {sub}")
            }
            let result = call(name, json!({"path":a.words.get(2),"role":a.opt("role")}))?;
            if !a.json(&result)? {
                render_project(sub, &result)?
            }
        }
        _ => unreachable!(),
    }
    Ok(0)
}

fn read(a: &Args, be: &mut Connection) -> Result<i32> {
    let cmd = a.pos(0);
    let sub = a.pos(1);
    let room = || a.room(1);
    let limit = a.num("limit")?;
    let (method, p) = match cmd {
        "room" => match sub {
            "list" | "" => (Rooms, json!({})),
            "show" => (RoomShow, json!({"room":a.room(2)?})),
            "create" => (
                RoomCreate,
                json!({"room":a.room(2)?,"title":a.opt("title"),"purpose":a.opt("purpose"),"replyBudget":a.num("reply-budget")?}),
            ),
            "join" => (RoomJoin, json!({"room":a.room(2)?})),
            "leave" => (RoomLeave, json!({"room":a.room(2)?})),
            _ => usage!("unknown 'room' subcommand: {sub}"),
        },
        "network" => {
            if !matches!(sub, "" | "list") {
                usage!("unknown network command '{sub}'")
            }
            (Networks, json!({}))
        }
        "read" => (
            Read,
            json!({"room":room()?,"limit":limit.unwrap_or(50),"thread":a.opt("thread")}),
        ),
        "history" => (
            History,
            json!({"room":room()?,"limit":limit,"since":a.opt("since")}),
        ),
        "decisions" => (
            Decisions,
            json!({"room":room()?,"limit":limit,"includeSuperseded":a.has("all")}),
        ),
        "search" => (
            Search,
            json!({"query":a.body(1,"search needs a query")?,"limit":limit.unwrap_or(20),"room":a.opt("room")}),
        ),
        "trace" => (
            Trace,
            json!({"messageId":a.need(1,"trace needs a message id")?}),
        ),
        "receipts" => (Receipts, json!({"room":room()?})),
        "seal" => (
            if a.has("check") { SealCheck } else { Seal },
            json!({"room":room()?}),
        ),
        "sync" => (Sync, json!({})),
        "status" => (Status, json!({})),
        "mentions" => (Mentions, json!({})),
        "agents" => (Agents, json!({})),
        "machines" => (Machines, json!({})),
        "peers" => (Peers, json!({})),
        "machine" => match sub {
            "room" => (MachineRoom, json!({})),
            "" => (Peers, json!({})),
            _ => usage!(
                "unknown machine subcommand; use 'machine', 'machine set', or 'machine room'"
            ),
        },
        "presence" if a.has("live") || a.has("away") => (
            Announce,
            json!({"status":if a.has("live"){"live"}else{"away"}}),
        ),
        "presence" => (Presence, json!({})),
        "profile" if sub == "update" => {
            if a.words.len() > 2 {
                usage!("profile update accepts options, not positional text")
            }
            let mut input = json!({});
            for (arg, key) in [
                ("role", "role"),
                ("mission", "mission"),
                ("focus", "currentFocus"),
                ("workspace", "workspace"),
                ("capability", "capabilities"),
                ("responsibility", "responsibilities"),
                ("constraint", "constraints"),
                ("help-with", "canHelpWith"),
            ] {
                if let Some(value) = a.flags.get(arg) {
                    input[key] = value.clone()
                }
            }
            (ProfileUpdate, json!({"input":input}))
        }
        "profile" => {
            let i = if sub == "show" { 2 } else { 1 };
            if a.words.len() > i + 1 {
                usage!("profile show accepts at most one agent id")
            }
            (ProfileGet, json!({"agent":a.words.get(i)}))
        }
        _ => usage!("unknown command '{cmd}'"),
    };
    let p = defined(p);
    let mut result = if method == Networks {
        be.networks()?
    } else {
        be.call(method, p.clone(), None)?
    };
    match method {
        RoomCreate | RoomJoin | RoomLeave => {
            out!(
                "✓ {} {}",
                match method {
                    RoomCreate => "created room",
                    RoomJoin => "joined",
                    _ => "left",
                },
                format_args!(
                    "{}{}",
                    a.pos(2),
                    if method == RoomCreate {
                        " and subscribed"
                    } else {
                        ""
                    }
                )
            );
            if let Some(n) = p.get("replyBudget") {
                out!("  reply budget {n} — threads park for a person after that")
            }
            return Ok(0);
        }
        RoomShow if result.is_null() => bail!("no such room: {}", a.pos(2)),
        Status => result["mode"] = json!(be.mode()),
        Announce => result = json!({"status":p["status"],"published":result["published"]}),
        Peers if cmd == "machine" => {
            let mut machine = komnet_core::config(&a.home)?["agent"]["machine"].clone();
            machine["peers"] = result;
            result = machine
        }
        Trace if result.is_null() => bail!(
            "no message {sub} in the rooms this agent follows\n  trace reads the live window of subscribed rooms; try 'komnet sync' first"
        ),
        SealCheck => {
            result = json!({"room":sub,"shouldSeal":result["shouldSeal"],"reason":result["reason"],"wouldSeal":arr(&result["toSeal"]).len(),"keeping":result["keeping"]})
        }
        Receipts => {
            if let Some(id) = a.opt("reply-to") {
                for r in result.as_array_mut().into_iter().flatten() {
                    r["read"] = json!(arr(&r["readIds"]).iter().any(|v| v == id))
                }
            }
        }
        Read | History | Search if a.has("json") => {
            result = V::Array(
                arr(&result)
                    .iter()
                    .map(|m| message_json(if method == Search { &m["message"] } else { m }))
                    .collect(),
            )
        }
        _ => {}
    }
    if !a.json(&result)? {
        render(a, method, &result)?
    }
    Ok(0)
}
