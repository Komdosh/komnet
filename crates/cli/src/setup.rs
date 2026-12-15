use super::*;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, value};

const TARGETS: [&str; 4] = ["claude-code", "claude-desktop", "cursor", "codex"];

fn path(target: &str) -> Result<PathBuf> {
    let home = komnet_daemon::supervisor::user_home()?;
    Ok(match target {
        "claude-code" => env::current_dir()?.join(".mcp.json"),
        "cursor" => env::current_dir()?.join(".cursor/mcp.json"),
        "codex" => env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"))
            .join("config.toml"),
        "claude-desktop" if cfg!(windows) => env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Claude/claude_desktop_config.json"),
        "claude-desktop" => home
            .join(if cfg!(target_os = "macos") {
                "Library/Application Support/Claude"
            } else {
                ".config/Claude"
            })
            .join("claude_desktop_config.json"),
        _ => unreachable!(),
    })
}
fn identity(target: &str) -> Option<String> {
    let raw = fs::read_to_string(path(target).ok()?).ok()?;
    if target == "codex" {
        let doc = raw.parse::<DocumentMut>().ok()?;
        let srv = doc.get("mcp_servers")?.get("komnet")?;
        Some(
            srv.get("env")
                .and_then(|v| v.get("KOMNET_HOME"))
                .and_then(Item::as_str)
                .unwrap_or_default()
                .into(),
        )
    } else {
        let doc: V = serde_json::from_str(&raw).ok()?;
        Some(s(&doc["mcpServers"].get("komnet")?["env"]["KOMNET_HOME"]).into())
    }
}
fn edit_codex(raw: &str, home: Option<&str>, remove: bool) -> Result<(String, &'static str)> {
    let mut doc = raw.parse::<DocumentMut>().context("invalid Codex TOML")?;
    let label = "[mcp_servers.komnet]";
    let exists = doc
        .get("mcp_servers")
        .and_then(|m| m.get("komnet"))
        .is_some();
    if remove {
        if !exists {
            return Ok((raw.into(), label));
        }
        doc["mcp_servers"]
            .as_table_like_mut()
            .context("invalid MCP server table")?
            .remove("komnet");
        return Ok((doc.to_string(), label));
    }
    if !exists {
        if doc.get("mcp_servers").is_none() {
            let mut servers = Table::new();
            servers.set_implicit(true);
            doc["mcp_servers"] = Item::Table(servers)
        }
        ensure!(
            doc["mcp_servers"].is_table(),
            "expected mcp_servers to be a table"
        );
        let mut table = Table::new();
        table["command"] = value("komnet");
        let mut args = Array::new();
        args.push("mcp");
        table["args"] = value(args);
        doc["mcp_servers"]["komnet"] = Item::Table(table);
    }
    if let Some(home) = home {
        let server = doc["mcp_servers"]["komnet"]
            .as_table_like_mut()
            .context("invalid Codex komnet server table")?;
        if !server.contains_key("env") {
            server.insert("env", value(InlineTable::new()));
        }
        let env = server
            .get_mut("env")
            .context("missing env")?
            .as_table_like_mut()
            .context("invalid Codex komnet environment table")?;
        if let Some(prior) = env.get("KOMNET_HOME") {
            ensure!(
                prior.is_str(),
                "unsupported KOMNET_HOME value; make it a quoted string and run setup again"
            );
            if prior.as_str() == Some(home) {
                return Ok((raw.into(), label));
            }
        }
        env.insert("KOMNET_HOME", value(home));
        if exists {
            return Ok((doc.to_string(), "[mcp_servers.komnet] identity"));
        }
    } else if exists {
        return Ok((raw.into(), label));
    }
    Ok((doc.to_string(), label))
}
fn prune_empty(obj: &mut V, key: &str) {
    if obj[key].as_array().is_some_and(Vec::is_empty)
        || obj[key].as_object().is_some_and(serde_json::Map::is_empty)
    {
        obj.as_object_mut().unwrap().remove(key);
    }
}
fn edit_json(
    raw: &str,
    home: Option<&str>,
    remove: bool,
    hooks: bool,
) -> Result<(String, &'static str)> {
    let mut cfg = if raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str::<V>(raw)?
    };
    ensure!(cfg.is_object(), "expected a JSON configuration object");
    let prior = cfg.clone();
    let label = if hooks {
        ensure!(
            cfg["hooks"].is_null() || cfg["hooks"].is_object(),
            "invalid Claude Code hooks"
        );
        let inbox = |h: &V| s(&h["command"]).contains("komnet inbox");
        for event in ["SessionStart", "Stop"] {
            if event == "SessionStart" && !remove {
                if !arr(&cfg["hooks"][event])
                    .iter()
                    .any(|e| arr(&e["hooks"]).iter().any(inbox))
                {
                    if cfg["hooks"][event].is_null() {
                        cfg["hooks"][event] = json!([])
                    }
                    cfg["hooks"][event]
                        .as_array_mut()
                        .context("invalid SessionStart hooks")?
                        .push(
                            json!({"hooks":[{"type":"command","command":"komnet inbox --brief"}]}),
                        );
                }
            } else if cfg["hooks"][event].is_array() {
                let entries = cfg["hooks"][event].as_array_mut().unwrap();
                entries.retain_mut(|e| {
                    if !arr(&e["hooks"]).iter().any(inbox) {
                        return true;
                    }
                    e["hooks"].as_array_mut().unwrap().retain(|h| !inbox(h));
                    !arr(&e["hooks"]).is_empty()
                });
                prune_empty(&mut cfg["hooks"], event);
            }
        }
        prune_empty(&mut cfg, "hooks");
        if remove {
            "inbox hooks"
        } else {
            "SessionStart hook"
        }
    } else {
        ensure!(
            cfg["mcpServers"].is_null() || cfg["mcpServers"].is_object(),
            "invalid MCP server map"
        );
        if remove {
            if cfg["mcpServers"].get("komnet").is_some() {
                cfg["mcpServers"].as_object_mut().unwrap().remove("komnet");
                prune_empty(&mut cfg, "mcpServers")
            }
        } else {
            cfg["mcpServers"]["komnet"] = defined(
                json!({"command":"komnet","args":["mcp"],"env":home.map(|h|json!({"KOMNET_HOME":h}))}),
            );
        }
        "MCP server entry"
    };
    Ok((
        if prior == cfg {
            raw.to_owned()
        } else {
            format!("{cfg:#}\n")
        },
        label,
    ))
}
fn edit(path: &Path, home: Option<&str>, remove: bool, hooks: bool) -> Result<V> {
    let raw = if path.try_exists()? {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let (new, what) = if path.ends_with("config.toml") {
        edit_codex(&raw, home, remove)?
    } else {
        edit_json(&raw, home, remove, hooks)?
    };
    let action = if raw == new {
        "unchanged"
    } else {
        let actual = if path.exists() {
            path.canonicalize()?
        } else {
            path.to_owned()
        };
        let dir = actual.parent().context("missing editor config directory")?;
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        if let Ok(meta) = fs::metadata(&actual) {
            tmp.as_file().set_permissions(meta.permissions())?
        }
        tmp.write_all(new.as_bytes())?;
        tmp.persist(&actual)?;
        if remove {
            "removed"
        } else if raw.is_empty() {
            "created"
        } else {
            "updated"
        }
    };
    Ok(json!({"path":path,"action":action,"what":what}))
}
pub fn configure(a: &Args) -> Result<i32> {
    let target = a.pos(1);
    let remove = a.pos(0) == "uninstall";
    if !TARGETS.contains(&target) {
        usage!("{} needs a tool: {}", a.pos(0), TARGETS.join(" | "))
    }
    let mut pin = env::var_os("KOMNET_HOME").map(|_| a.home.clone());
    if !remove && let Some(id) = a.opt("agent") {
        assert_agent_id(id)?;
        if pin.is_none() || komnet_core::config(&a.home).unwrap_or_default()["agent"]["id"] != id {
            pin = Some(registry(&a.home).join("agents").join(id))
        }
        ensure!(
            pin.as_ref().unwrap().join("config.yaml").is_file(),
            "no agent '{id}' on this machine\n  create it first: komnet agent add {id} --repo <transport>"
        )
    }
    let mut warnings = vec![];
    let home = pin.as_deref().and_then(Path::to_str);
    if !remove {
        let sharing = TARGETS
            .iter()
            .filter(|t| **t != target && identity(t).as_deref() == Some(home.unwrap_or_default()))
            .copied()
            .collect::<Vec<_>>();
        if !sharing.is_empty() {
            warnings.push(format!("{} already use this same komnet identity ({}). Messages between these tools will be silently dropped — routing never delivers a message back to its own author, so neither side sees an error or an inbox item. Give each tool its own: komnet agent add <id> --repo <transport> && komnet setup {target} --agent <id>",sharing.join(" and "),home.unwrap_or("the default home")))
        }
    }
    let mut changes = vec![edit(&path(target)?, home, remove, false)?];
    if target == "claude-code" {
        changes.push(edit(
            &env::current_dir()?.join(".claude/settings.json"),
            home,
            remove,
            true,
        )?)
    }
    let mut notes=vec![match (target,remove){
 ("claude-code",true)=>"Restart Claude Code to unload the standalone server and hooks.",
 ("claude-code",false)=>"One hook, at session start, inside the session you already opened — no extra agent is started and nothing extra is billed. During a session your agent decides when to check.",
 ("claude-desktop",true)=>"Quit and reopen Claude Desktop to unload the server.",
 ("claude-desktop",false)=>"Quit and reopen Claude Desktop to load the server.",
 ("cursor",true)=>"Reload Cursor to unload the server.",
 ("cursor",false)=>"Reload Cursor, then enable the komnet server in Settings → MCP.",
 (_,true)=>"Restart Codex to unload the server.",
 (_,false)=>"Restart Codex to load the server.",
 }.to_string()];
    if remove {
        notes.push(
            "KomNet data, the CLI, daemon service, and marketplace plugins were not removed."
                .into(),
        )
    } else {
        if target == "claude-code" {
            notes.push("Restart Claude Code (or run /mcp) to pick up the server.".into())
        }
        if target == "claude-desktop" {
            notes.push("Claude Desktop has no hooks, so ask your agent to check komnet_inbox at the start of a session.".into())
        }
        if let Some(h) = home {
            notes.push(format!(
                "This tool now runs as its own agent, with KOMNET_HOME={h}."
            ))
        }
        notes.push(
            "Nothing here starts an agent: komnet stages messages and a live agent drains them."
                .into(),
        );
        let selected = pin.as_ref().unwrap_or(&a.home);
        let path = selected.join("config.yaml");
        if path.is_file() {
            let old = komnet_core::config(selected)?;
            let result =
                komnet_core::dispatch(selected, None, "agentTool", &json!({"tool":target}))?;
            let changed = old["agent"]["tool"] != target;
            changes.push(json!({"path":path,"what":"agent tool identity","action":if changed{"updated"}else{"unchanged"}}));
            if !arr(&result["publishFailures"]).is_empty() {
                warnings.push(format!("Tool identity is correct locally, but some remote cards/profiles could not be refreshed yet: {}",names(&result["publishFailures"])))
            }
        }
    }
    if !a.json(&json!({"target":target,"changes":changes,"notes":notes,"warnings":warnings}))? {
        out!("{target}");
        for change in changes {
            out!(
                "{} {} → {} ({})",
                if change["action"] == "unchanged" {
                    "="
                } else {
                    "✓"
                },
                s(&change["what"]),
                s(&change["path"]),
                s(&change["action"])
            )
        }
        out!();
        for w in warnings {
            out!("! {w}\n")
        }
        for n in notes {
            out!("  {n}")
        }
    }
    Ok(0)
}
