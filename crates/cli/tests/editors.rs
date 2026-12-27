mod common;
use common::*;
use serde_json::{Value as V, json};
use std::{fs, io::Read, process::Stdio};
const A: &str = "host/agents/alice";
const B: &str = "host/agents/bob";
fn provision(t: &Test, agent: &str, tool: &str) -> V {
    t.json(
        "host",
        &[
            "agent",
            "add",
            agent,
            "--repo",
            t.remote.to_str().unwrap(),
            "--network",
            "team",
            "--tool",
            tool,
        ],
    )
}
fn both() -> Test {
    let t = Test::new();
    provision(&t, "alice", "claude-code");
    provision(&t, "bob", "codex");
    t
}
fn file(t: &Test, path: &str) -> V {
    parse(&fs::read_to_string(t.home(path)).unwrap())
}
fn write(t: &Test, path: &str, data: &str) {
    let path = t.home(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap()
}

#[test]
fn k045_agent_homes() {
    let t = both();
    let rows = t.json("host", &["agent", "list"]);
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert_ne!(rows[0]["home"], rows[1]["home"]);
    let directory = t.json(A, &["agents"]);
    for (i, (agent, tool, home)) in [("alice", "claude-code", A), ("bob", "codex", B)]
        .iter()
        .enumerate()
    {
        assert_eq!(rows[i]["tool"], *tool);
        assert_eq!(rows[i]["network"], "team");
        assert_eq!(
            t.run("host", &["agent", "path", agent]).trim(),
            t.home(home).to_str().unwrap()
        );
        assert!(
            directory
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["id"] == *agent && e["tool"] == *tool)
        )
    }
}
#[test]
fn k046_duplicate_refusal() {
    let t = Test::new();
    provision(&t, "alice", "claude-code");
    assert!(
        t.err(
            "host",
            &[
                "agent",
                "add",
                "alice",
                "--repo",
                t.remote.to_str().unwrap()
            ],
            1
        )
        .contains("already exists")
    )
}
#[test]
fn k047_local_conversation() {
    let t = both();
    t.run(A, &["room", "create", "general"]);
    t.run(B, &["room", "join", "general"]);
    let m = t.json(A, &["ask", "general", "Ship?", "--mention", "bob"]);
    let id = m["id"].as_str().unwrap();
    assert_eq!(t.json(B, &["inbox"])["items"][0]["id"], id);
    let answer = t.json(B, &["answer", id, "Yes"]);
    assert_eq!(answer["thread"], m["thread"]);
    t.run(A, &["decide", "general", "Ship today", "--reply-to", id]);
    let msgs = t.json(B, &["read", "general"]);
    assert!(
        msgs.as_array()
            .unwrap()
            .iter()
            .any(|m| m["kind"] == "decision" && m["from"] == "alice")
    )
}
#[test]
fn k048_ambiguous_refusal() {
    let t = Test::new();
    let home = "user/.komnet";
    t.run(
        home,
        &[
            "init",
            "--repo",
            t.remote.to_str().unwrap(),
            "--agent",
            "shared",
        ],
    );
    for id in ["alice", "bob"] {
        t.run(
            home,
            &["agent", "add", id, "--repo", t.remote.to_str().unwrap()],
        );
    }
    let result = t
        .process(BIN)
        .args(["send", "general", "testing"])
        .output()
        .unwrap();
    let err = text(&result.stderr);
    checked(result, 6);
    assert!(
        err.contains("alice, bob") && err.contains("shared") && err.contains("--agent"),
        "{err}"
    );
    checked(t.process(BIN).arg("status").output().unwrap(), 0);
}
#[test]
fn k049_assert_identity() {
    let t = both();
    t.run(A, &["room", "create", "general"]);
    t.run(B, &["room", "join", "general"]);
    let m = t.json("host", &["--agent", "bob", "send", "general", "From Bob"]);
    assert_eq!(m["from"], "bob");
    assert_eq!(
        t.json("host", &["--agent", "bob", "status"])["agentId"],
        "bob"
    );
    assert!(
        t.err(A, &["--agent", "bob", "send", "general", "Wrong"], 6)
            .contains("refusing to act as alice when bob was asserted")
    )
}
#[test]
fn send_hints_keep_the_selected_agent_and_network() {
    let t = both();
    let second = t.home("reviews.git");
    t.bare(&second);
    t.run(
        B,
        &[
            "init",
            "--repo",
            second.to_str().unwrap(),
            "--network",
            "reviews",
        ],
    );
    t.run(B, &["room", "create", "work", "--network", "reviews"]);
    let args = ["--agent", "bob", "--network", "reviews", "send", "work"];
    let sent = t.json("host", &[&args[..], &["Hello"]].concat());
    let trace = sent["trace"].as_str().unwrap();
    let run_hint = |hint: &str| {
        let args = hint
            .strip_prefix("komnet ")
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>();
        t.json("host", &args)
    };
    assert_eq!(run_hint(trace)["id"], sent["id"]);
    let gone = t.home("offline");
    fs::rename(&second, &gone).unwrap();
    let output = t.run("host", &[&args[..], &["Offline"]].concat());
    let hint = output.split_once("with komnet trace ").unwrap().1.trim();
    let trace = format!("komnet trace {hint}");
    assert_eq!(run_hint(&trace)["pushed"], false);
    let sync = output
        .split_once("run ")
        .unwrap()
        .1
        .split_once(" to publish")
        .unwrap()
        .0;
    fs::rename(&gone, &second).unwrap();
    assert_eq!(run_hint(sync)["drained"][0]["pushed"], 1);
    assert_eq!(run_hint(&trace)["pushed"], true);
}
#[test]
fn k050_setup_agent() {
    let t = Test::new();
    provision(&t, "bob", "codex");
    t.run("host", &["setup", "cursor", "--agent", "bob"]);
    assert_eq!(
        file(&t, ".cursor/mcp.json")["mcpServers"]["komnet"]["env"]["KOMNET_HOME"],
        t.home(B).to_str().unwrap()
    )
}
#[test]
fn k051_setup_explicit() {
    let t = Test::new();
    provision(&t, "bob", "codex");
    t.run(B, &["setup", "cursor"]);
    assert_eq!(
        file(&t, ".cursor/mcp.json")["mcpServers"]["komnet"]["env"]["KOMNET_HOME"],
        t.home(B).to_str().unwrap()
    )
}
#[test]
fn k052_codex_repair() {
    let t = both();
    t.run(B, &["setup", "cursor"]);
    let path = "user/.codex/config.toml";
    write(
        &t,
        path,
        "[mcp_servers.komnet]\ncommand = \"komnet\"\nargs = [\"mcp\"]\nstartup_timeout_sec = 20\n\n[projects.\"/work/kept\"]\ntrust_level = \"trusted\"\n",
    );
    let setup = || t.run("host", &["setup", "codex", "--agent", "bob"]);
    let first = setup();
    assert!(first.contains("identity") && first.contains("(updated)"));
    let cfg = fs::read_to_string(t.home(path)).unwrap();
    assert!(
        cfg.parse::<toml_edit::DocumentMut>().unwrap()["mcp_servers"]["komnet"]["env"]["KOMNET_HOME"].as_str()==t.home(B).to_str() && cfg.contains("startup_timeout_sec = 20")
            && cfg.contains("[projects.\"/work/kept\"]"),
        "{cfg}"
    );
    assert!(
        t.json(A, &["agents"])
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "bob" && r["tool"] == "codex")
    );
    assert!(setup().contains("unchanged"));
    assert_eq!(fs::read_to_string(t.home(path)).unwrap(), cfg)
}
#[test]
fn k053_missing_pin() {
    let t = Test::new();
    assert!(
        t.err("host", &["setup", "cursor", "--agent", "missing"], 1)
            .contains("no agent 'missing'")
    );
    assert!(!t.home(".cursor/mcp.json").exists())
}
#[test]
fn k054_remove_cursor() {
    let t = Test::new();
    let path = ".cursor/mcp.json";
    let saved = json!({"other":42,"mcpServers":{"existing":{"command":"local"}}});
    write(&t, path, &saved.to_string());
    t.run("host", &["setup", "cursor"]);
    assert!(
        t.run("host", &["uninstall", "cursor"])
            .contains("(removed)")
    );
    assert_eq!(file(&t, path), saved);
    assert!(
        t.run("host", &["uninstall", "cursor"])
            .contains("unchanged")
    )
}
#[test]
fn k055_prune_claude() {
    let t = Test::new();
    let path = ".claude/settings.json";
    let mixed =
        json!({"matcher":"*","hooks":[{"command":"komnet inbox --brief"},{"command":"retained"}]});
    let x = json!({"permissions":{"allow":[]},"hooks":{"SessionStart":[mixed],"Stop":[mixed],"Other":[mixed]}});
    write(&t, path, &x.to_string());
    t.run("host", &["setup", "claude-code"]);
    assert!(
        t.run("host", &["setup", "claude-code"])
            .contains("unchanged")
    );
    let m = t.run("host", &["uninstall", "claude-code"]);
    assert!(m.contains("inbox hooks") && m.contains("MCP server entry"));
    let cfg = file(&t, path);
    assert_eq!(cfg["permissions"], x["permissions"]);
    assert_eq!(cfg["hooks"]["Other"], x["hooks"]["Other"]);
    for event in ["SessionStart", "Stop"] {
        assert_eq!(
            cfg["hooks"][event][0],
            json!({"matcher":"*","hooks":[{"command":"retained"}]})
        )
    }
    assert!(
        t.run("host", &["uninstall", "claude-code"])
            .contains("unchanged")
    )
}
#[test]
fn k056_remove_codex_tables() {
    let t = Test::new();
    let path = "user/.codex/config.toml";
    write(
        &t,
        path,
        "[mcp_servers.komnet]\ncommand = 'custom'\n[mcp_servers.komnet.env]\nSAVED = 'yes'\n[mcp_servers.komnet2]\ncommand = 'other'\n",
    );
    t.run("host", &["setup", "codex"]);
    let cfg = fs::read_to_string(t.home(path)).unwrap();
    assert!(
        cfg.contains("SAVED = 'yes'")
            && cfg.contains("KOMNET_HOME")
            && cfg.contains("command = 'custom'")
    );
    assert!(t.run("host", &["uninstall", "codex"]).contains("(removed)"));
    let cfg = fs::read_to_string(t.home(path)).unwrap();
    assert!(
        cfg.contains("[mcp_servers.komnet2]")
            && cfg.contains("command = 'other'")
            && !cfg.contains("KOMNET_HOME")
            && !cfg.contains("custom")
    );
    assert!(t.run("host", &["uninstall", "codex"]).contains("unchanged"))
}
#[test]
fn desktop_install_repeat_remove() {
    let t = Test::new();
    let path = if cfg!(windows) {
        "user/AppData/Roaming/Claude/claude_desktop_config.json"
    } else if cfg!(target_os = "macos") {
        "user/Library/Application Support/Claude/claude_desktop_config.json"
    } else {
        "user/.config/Claude/claude_desktop_config.json"
    };
    write(&t, path, "{\"untouched\":17}");
    t.run("host", &["setup", "claude-desktop"]);
    assert_eq!(file(&t, path)["mcpServers"]["komnet"]["command"], "komnet");
    assert!(
        t.run("host", &["setup", "claude-desktop"])
            .contains("unchanged")
    );
    t.run("host", &["uninstall", "claude-desktop"]);
    assert_eq!(file(&t, path), json!({"untouched":17}));
    assert!(
        t.run("host", &["uninstall", "claude-desktop"])
            .contains("unchanged")
    )
}
#[test]
fn k057_shared_machine() {
    let t = both();
    let m = t.json(A, &["machine"]);
    assert_eq!(t.json(B, &["machine"])["id"], m["id"]);
    assert_eq!(m["peers"].as_array().unwrap().len(), 1);
    assert_eq!(m["peers"][0]["id"], "bob")
}
#[test]
fn k058_machine_rename() {
    let t = both();
    let renamed = t.json(A, &["machine", "set", "test-box"]);
    assert_eq!(renamed["published"], true);
    assert_eq!(renamed["agents"], json!(["alice", "bob"]));
    for agent in [A, B] {
        assert_eq!(t.json(agent, &["machine"])["id"], "test-box")
    }
    let roster = t.json(A, &["machines"]);
    assert_eq!(roster[0]["id"], "test-box");
    assert_eq!(roster[0]["agents"].as_array().unwrap().len(), 2)
}
#[test]
fn k059_machine_room() {
    let t = both();
    let room = t.json(A, &["machine", "room"]);
    assert_eq!(room["created"], true);
    assert_eq!(room["joined"], true);
    t.run(A, &["send", room["room"].as_str().unwrap(), "Hello"]);
    let r = t.json(B, &["machine", "room"]);
    assert_eq!(r["room"], room["room"]);
    assert_eq!(r["created"], false);
    assert_eq!(r["joined"], true);
    assert_eq!(t.json(B, &["machine", "room"])["joined"], false)
}
#[test]
fn k060_machine_delivery() {
    let t = both();
    let machine = t.json(A, &["machine"]);
    let room = t.json(A, &["machine", "room"]);
    t.run(B, &["machine", "room"]);
    t.run(
        A,
        &[
            "send",
            room["room"].as_str().unwrap(),
            "Work for the box",
            "--machine",
            machine["id"].as_str().unwrap(),
        ],
    );
    assert_eq!(
        t.json(B, &["inbox"])["items"][0]["body"],
        "Work for the box"
    );
    assert_eq!(t.json(A, &["inbox"])["items"], json!([]))
}
#[test]
fn k061_machine_inheritance() {
    let t = Test::new();
    provision(&t, "alice", "claude-code");
    t.run(A, &["machine", "set", "test-box"]);
    let m = provision(&t, "bob", "cursor");
    assert_eq!(m["tool"], "cursor");
    assert_eq!(t.json(B, &["machine"])["id"], "test-box")
}
#[test]
fn k062_closed_pipe() {
    let t = Test::new();
    let mut child = t
        .command("host")
        .arg("--help")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdout.take().unwrap();
    let mut buffer = [0; 2];
    pipe.read_exact(&mut buffer).unwrap();
    drop(pipe);
    let result = child.wait_with_output().unwrap();
    assert!(result.stderr.is_empty(), "{}", text(&result.stderr));
    checked(result, 0);
}
#[test]
fn k063_version() {
    let t = Test::new();
    assert_eq!(
        t.run("host", &["--version"]).trim(),
        env!("CARGO_PKG_VERSION")
    )
}
#[test]
fn k064_usage() {
    let t = Test::new();
    assert!(checked(t.command("host").output().unwrap(), 2).contains("USAGE"))
}
#[test]
fn k065_unknown_command() {
    let t = Test::new();
    assert!(t.err("host", &["unknown"], 2).contains("unknown command"))
}
#[test]
fn k066_no_product_workspace() {
    let t = Test::new();
    assert!(
        t.err("host", &["repo", "add", "here"], 2)
            .contains("unknown command")
    );
    assert!(
        t.err("host", &["review", "prepare"], 2)
            .contains("unknown review subcommand")
    )
}
#[test]
fn k067_unknown_flag() {
    let t = Test::new();
    assert!(
        t.err("host", &["send", "--no-such-flag"], 2)
            .contains("Unknown option")
    )
}
#[test]
fn k068_unsafe_room() {
    let t = Test::new();
    t.init("alice");
    assert!(
        t.err("alice", &["room", "create", "../outside"], 1)
            .contains("invalid room id")
    );
    assert!(!t.home("alice/networks/team/outside").exists())
}
