use super::*;
pub fn home() -> PathBuf {
    env::var_os("KOMNET_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::home_dir().unwrap_or_default().join(".komnet"))
}
pub fn registry(h: &Path) -> &Path {
    if let Some(parent) = h.parent()
        && parent.file_name().is_some_and(|x| x == "agents")
    {
        parent.parent().unwrap_or(h)
    } else {
        h
    }
}
pub fn valid_network(id: &str) -> Result<()> {
    ensure!(
        id.split('/').all(|part| !matches!(part, "" | "." | "..")
            && !part.contains(['\\', '\0'])
            && (!cfg!(windows) || !part.contains(':'))),
        "invalid network id {id:?}"
    );
    Ok(())
}
pub fn line(text: &V, field: &str, max: usize) -> Result<String> {
    let v = text
        .as_str()
        .with_context(|| format!("{field} must be a string"))?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    ensure!(!v.is_empty(), "{field} must not be empty");
    ensure!(
        v.encode_utf16().count() <= max,
        "{field} must be at most {max} characters"
    );
    Ok(v)
}
pub(crate) fn machine(prior: &V) -> Result<V> {
    let host = transport::host();
    let label = prior["label"].as_str().unwrap_or(&host).trim();
    let label = if label.is_empty() { "unknown" } else { label };
    let mut id = env::var("KOMNET_MACHINE_ID")
        .ok()
        .filter(|x| wire::valid_agent(x))
        .or_else(|| wire::slugify(label.split('.').next().unwrap(), 39))
        .unwrap_or_else(|| "unknown-machine".into());
    if !prior["id"].is_null() {
        id = wire::assert_machine_id(s(&prior["id"]))?.to_owned();
    }
    Ok(json!({"id":id,"label":label}))
}
pub(crate) fn config_defaults() -> Result<V> {
    let user = env::var("USER")
        .or_else(|_| env::var("USERNAME"))
        .unwrap_or_else(|_| "unknown".into());
    let tz = env::var("TZ")
        .ok()
        .or_else(|| {
            fs::read_link("/etc/localtime")
                .ok()?
                .to_str()?
                .split_once("zoneinfo/")
                .map(|x| x.1.to_string())
        })
        .unwrap_or_else(|| "UTC".into());
    Ok(
        json!({"v":1,"agent":{"id":format!("{user}-cli"),"displayName":format!("{user}'s cli"),"human":{"name":user,"timezone":tz},"tool":"cli","machine":machine(&V::Null)?},"networks":{},"defaultNetwork":null,"projects":{}}),
    )
}
pub fn config(home: &Path) -> Result<V> {
    let path = home.join("config.yaml");
    if !path.try_exists()? {
        return config_defaults();
    }
    load_file(&path)
}
pub(crate) fn load_file(path: &Path) -> Result<V> {
    let mut cfg = yaml(path)?;
    ensure!(cfg.is_object(), "invalid config");
    wire::assert_agent_id(s(&cfg["agent"]["id"]))?;
    let a = &mut cfg["agent"];
    a["machine"] = machine(&a["machine"])?;
    a["tool"] = line(a.get("tool").unwrap_or(&json!("cli")), "agent tool", 64)?.into();
    for k in ["projects", "networks"] {
        if cfg[k].is_null() {
            cfg[k] = json!({});
        }
        ensure!(cfg[k].is_object(), "{k} must be a mapping");
    }
    for (id, net) in cfg["networks"].as_object().unwrap() {
        valid_network(id)?;
        ensure!(net["id"] == *id, "network id mismatch");
        for room in arr(&net["subscriptions"]) {
            wire::assert_room_id(s(room))?;
        }
    }
    let mut roles = BTreeMap::new();
    for (path, b) in cfg["projects"].as_object_mut().unwrap() {
        let p = Path::new(path);
        ensure!(
            p.is_absolute() && !p.components().any(|c| c == std::path::Component::ParentDir),
            "project path must be canonical and absolute"
        );
        let role = line(&b["role"], "project role", 120)?;
        b["role"] = role.clone().into();
        let network = s(&b["network"]).to_string();
        ensure!(
            roles
                .insert(network, role.clone())
                .is_none_or(|old| old == role),
            "projects assign different roles to network"
        );
    }
    for id in roles.keys() {
        ensure!(cfg["networks"][id].is_object(), "unknown network {id}");
    }
    Ok(cfg)
}
pub fn save(home: &Path, cfg: &V) -> Result<()> {
    atomic(
        &home.join("config.yaml"),
        serde_yaml::to_string(cfg)?.as_bytes(),
    )
}
pub fn binding<'a>(cfg: &'a V, cwd: &Path) -> Option<(&'a String, &'a V)> {
    let projects = cfg["projects"].as_object()?;
    if projects.is_empty() {
        return None;
    }
    // Windows canonical paths use a verbatim drive or UNC prefix. Compare
    // both sides in the same form that project bind persisted.
    #[cfg(windows)]
    let canonical = cwd.canonicalize().ok();
    #[cfg(windows)]
    let cwd = canonical.as_deref().unwrap_or(cwd);
    projects
        .iter()
        .filter(|(p, _)| cwd.starts_with(p))
        .max_by_key(|(p, _)| p.len())
}
pub fn select(cfg: &V, network: Option<&str>) -> Result<String> {
    let cwd = env::current_dir()?;
    let requested = network.or_else(|| binding(cfg, &cwd).and_then(|(_, b)| b["network"].as_str()));
    resolve_network(cfg, requested)
}

/// Resolve the configured fallback without consulting the host's working directory.
pub fn resolve_network(cfg: &V, network: Option<&str>) -> Result<String> {
    let nets = cfg["networks"].as_object().context("missing networks")?;
    ensure!(
        !nets.is_empty(),
        "no networks configured — run: komnet init --repo <url>"
    );
    let id = network
        .or_else(|| cfg["defaultNetwork"].as_str())
        .or_else(|| {
            if nets.len() == 1 {
                nets.keys().next().map(String::as_str)
            } else {
                None
            }
        })
        .context("several networks configured; pass --network <id>")?;
    ensure!(
        nets.contains_key(id),
        "unknown network {id:?}; have: {}",
        nets.keys().cloned().collect::<Vec<_>>().join(", ")
    );
    Ok(id.into())
}
pub fn select_network(home: &Path, network: Option<&str>) -> Result<String> {
    select(&config(home)?, network)
}
fn init(h: &Path, network: Option<&str>, p: &V, add: bool) -> Result<V> {
    let remote = s(&p["remote"]);
    ensure!(
        !remote.is_empty() && !remote.starts_with('-'),
        "init needs a repository"
    );
    let derived = wire::slugify(
        remote
            .trim_end_matches(".git")
            .rsplit(['/', '\\', ':'])
            .next()
            .unwrap_or("komnet"),
        63,
    )
    .unwrap_or_else(|| "komnet".into());
    let id = network.unwrap_or(&derived);
    valid_network(id)?;
    let root = registry(h);
    let _reg = Lock::acquire(&root.join("registry.lock"))?;
    let home = if add {
        root.join("agents")
            .join(wire::assert_agent_id(s(&p["agent"]))?)
    } else {
        h.to_owned()
    };
    ensure!(
        !add || !home.join("config.yaml").exists(),
        "agent '{}' already exists at {}",
        s(&p["agent"]),
        home.display()
    );
    let _guard = Lock::acquire(&home.join("config.lock"))?;
    let mut cfg = config(&home)?;
    if let Some(identity) = p.get("identity").filter(|v| v.is_object()) {
        ensure!(
            cfg["networks"] == json!({}) || cfg["agent"]["id"] == identity["id"],
            "home already belongs to a different agent"
        );
        cfg["agent"] = identity.clone();
    }
    if let Some(agent) = p["agent"].as_str() {
        wire::assert_agent_id(agent)?;
        ensure!(
            cfg["networks"] == json!({}) || cfg["agent"]["id"] == agent,
            "home already belongs to a different agent"
        );
        cfg["agent"]["id"] = json!(agent);
    }
    wire::assert_agent_id(s(&cfg["agent"]["id"]))?;
    if !p["tool"].is_null() {
        set_tool(&mut cfg, &p["tool"])?;
    }
    let marker = root.join("machine.json");
    if marker.try_exists()? {
        let doc: V = serde_json::from_slice(&fs::read(&marker)?)?;
        let mut stored = doc.get("machine").unwrap_or(&doc).clone();
        let machine_id = wire::assert_machine_id(s(&stored["id"]))
            .with_context(|| format!("{}: missing or invalid machine.id", marker.display()))?
            .to_owned();
        if s(&stored["label"]).trim().is_empty() {
            stored["label"] = machine_id.into();
        }
        cfg["agent"]["machine"] = machine(&stored)?;
    } else {
        if add {
            cfg["agent"]["machine"] = config(h)?["agent"]["machine"].clone();
        }
        write_machine(root, &cfg["agent"]["machine"])?;
    }
    if cfg["networks"][id].is_null() {
        cfg["networks"][id] = json!({"id":id,"remote":remote,"subscriptions":[]});
    } else {
        ensure!(
            cfg["networks"][id]["remote"] == remote,
            "network {id} already points to another transport"
        );
    }
    if cfg["defaultNetwork"].is_null() {
        cfg["defaultNetwork"] = id.into();
    }
    let net = Network::new(&home, id.into(), cfg)?;
    let _lock = net.lock()?;
    let store = net.store();
    let record = net.record();
    let local = Path::new(remote);
    let url = if local.is_dir() {
        let canonical = fs::canonicalize(local)?;
        let url = canonical.to_string_lossy();
        #[cfg(windows)]
        let url = if let Some(share) = url.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{share}")
        } else {
            url.strip_prefix(r"\\?\").unwrap_or(&url).to_owned()
        };
        url.to_string()
    } else {
        remote.to_owned()
    };
    if !store.try_exists()?
        && let Err(e) = git(
            &net.dir,
            &["clone", "--bare", "--filter=blob:none", "--", &url, "git"],
        )
    {
        ensure!(e.to_string().contains("filter") && !store.exists(), "{e}");
        git(&net.dir, &["clone", "--bare", "--", &url, "git"])?;
    }
    // A previous init may have stopped between cloning and saving config.
    // Never adopt or publish into a different repository under the same name.
    let actual = git(&store, &["config", "--get", "remote.origin.url"])?;
    let same_local = local.is_dir()
        && Path::new(&actual).is_absolute()
        && fs::canonicalize(&actual).is_ok_and(|p| fs::canonicalize(local).is_ok_and(|l| p == l));
    ensure!(
        actual == url || same_local,
        "network {id} already has a Git store for a different transport. Preserve it and retry with the original repository or another network name."
    );
    net.scope()?;
    if local.is_dir()
        && git(local, &["rev-parse", "--is-bare-repository"])
            .as_deref()
            .ok()
            == Some("false")
    {
        git(
            local,
            &["config", "receive.denyCurrentBranch", "updateInstead"],
        )?;
    }
    let mut created = false;
    if !record.try_exists()? {
        if git(&store, &["rev-parse", "--verify", "refs/heads/main"]).is_ok() {
            git(&store, &["worktree", "add", "../net", "main"])?;
        } else {
            created = true;
            git(
                &store,
                &["worktree", "add", "--orphan", "-b", "main", "../net"],
            )?;
            let manifest = messages::Manifest::new(id);
            commit(
                &record,
                ".komnet/net.yaml",
                &serde_yaml::to_string(&manifest)?,
                "komnet: initialise network",
                true,
            )?;
            git(
                &record,
                &["push", "--quiet", "--set-upstream", "origin", "main:main"],
            )?;
        }
    }
    net.publish_card(&V::Null)?;
    let _ = net.publish_profile(&V::Null, &V::Null);
    save(&home, &net.cfg)?;
    if add {
        return Ok(
            json!({"id":net.agent(),"tool":net.cfg["agent"]["tool"],"home":home,"network":network,"remote":remote}),
        );
    }
    Ok(
        json!({"createdNetwork":created,"networkId":id,"agent":net.agent(),"rooms":arr(&net.rooms()?).len()}),
    )
}
fn set_tool(cfg: &mut V, v: &V) -> Result<()> {
    let tool = line(v, "agent tool", 64)?;
    let a = &mut cfg["agent"];
    if a["displayName"] == format!("{}'s {}", s(&a["human"]["name"]), s(&a["tool"])) {
        a["displayName"] = format!("{}'s {tool}", s(&a["human"]["name"])).into();
    }
    a["tool"] = tool.into();
    Ok(())
}
fn write_machine(root: &Path, identity: &V) -> Result<()> {
    let v = json!({"v":1,"machine":identity});
    atomic(&root.join("machine.json"), format!("{v:#}\n").as_bytes())
}
fn identities(home: &Path, method: &str, p: &V) -> Result<V> {
    let root = registry(home);
    let _reg = Lock::acquire(&root.join("registry.lock"))?;
    let mut homes = vec![home.to_owned()];
    let mut failures = vec![];
    let mut agents = vec![];
    let mut m = config(home)?["agent"]["machine"].clone();
    if method == "machineSet" {
        m["id"] = wire::assert_machine_id(s(&p["id"]))?.into();
        write_machine(root, &m)?;
        homes.push(root.to_owned());
        homes.extend(entries(&root.join("agents"))?);
        homes.sort();
        homes.dedup();
    }
    for h in homes {
        if !h.join("config.yaml").exists() {
            continue;
        }
        let _config = Lock::acquire(&h.join("config.lock"))?;
        let mut cfg = config(&h)?;
        if method == "machineSet" {
            cfg["agent"]["machine"] = m.clone();
        } else {
            set_tool(&mut cfg, &p["tool"])?;
        }
        save(&h, &cfg)?;
        agents.push(s(&cfg["agent"]["id"]).to_owned());
        for id in cfg["networks"].as_object().unwrap().keys() {
            let net = Network::new(&h, id.clone(), cfg.clone())?;
            let _lock = net.lock()?;
            if let Err(e) = net
                .publish_card(&V::Null)
                .and_then(|_| net.publish_profile(&V::Null, &V::Null))
            {
                failures.push(format!(
                    "{} / {id}: {}",
                    net.agent(),
                    concise(&e.to_string())
                ));
            }
        }
    }
    agents.sort();
    Ok(
        json!({"machine":m,"agents":agents,"published":failures.is_empty(),"publishFailures":failures}),
    )
}
pub fn local(h: &Path, network: Option<&str>, method: &str, p: &V) -> Result<V> {
    match method {
        "init" | "agentAdd" => return init(h, network, p, method == "agentAdd"),
        "agentTool" | "machineSet" => return identities(h, method, p),
        _ => (),
    }
    let _guard = if matches!(method, "networkUse" | "projectBind" | "projectUnbind") {
        Some(Lock::acquire(&h.join("config.lock"))?)
    } else {
        None
    };
    let mut cfg = config(h)?;
    let current = binding(&cfg, &env::current_dir()?).map(|(path, _)| path.clone());
    if method == "projectUnbind" {
        let path = if let Some(raw) = p["path"].as_str() {
            Some(
                fs::canonicalize(raw)
                    .or_else(|_| std::path::absolute(raw))?
                    .to_string_lossy()
                    .into_owned(),
            )
        } else {
            current
        };
        let removed = path.as_ref().is_some_and(|x| !cfg["projects"][x].is_null());
        if removed {
            remove(&mut cfg["projects"], path.as_ref().unwrap());
            save(h, &cfg)?;
        }
        return Ok(json!({"removed":removed,"path":path}));
    }
    let id = select(
        &cfg,
        if method == "networkUse" {
            p["id"].as_str()
        } else {
            network
        },
    )?;
    match method {
        "networkUse" => {
            cfg["defaultNetwork"] = id.into();
            save(h, &cfg)?;
            Ok(V::Null)
        }
        "projectCurrent" => {
            if let Some(path) = current {
                Ok(
                    json!({"bound":true,"network":cfg["projects"][&path]["network"],"role":cfg["projects"][&path]["role"],"path":path}),
                )
            } else {
                Ok(json!({"bound":false,"network":id,"role":null,"path":null}))
            }
        }
        "projectBind" => {
            let dir = fs::canonicalize(p["path"].as_str().unwrap_or("."))?;
            ensure!(dir.is_dir(), "expected project directory");
            let path = dir.to_string_lossy();
            let role = line(&p["role"], "project role", 120)?;
            for (other, b) in cfg["projects"].as_object().unwrap() {
                ensure!(
                    other == &path || b["network"] != id || b["role"] == role,
                    "network {id} already publishes another role for this agent. one agent has one profile per network"
                );
            }
            cfg["projects"][path.as_ref()] = json!({"network":id,"role":role});
            save(h, &cfg)?;
            let err = Network::new(h, id.clone(), cfg)
                .and_then(|net| {
                    let _lock = net.lock()?;
                    net.publish_profile(&json!({"role":role}), &V::Null)
                })
                .err()
                .map(|e| e.to_string());
            Ok(
                json!({"path":path,"network":id,"role":role,"rolePublished":err.is_none(),"publishError":err}),
            )
        }
        _ => {
            let projects = method == "projectList";
            let key = if projects { "path" } else { "id" };
            let mut rows = vec![];
            for (name, item) in cfg[if projects { "projects" } else { "networks" }]
                .as_object()
                .unwrap()
            {
                let mut row = item.clone();
                row[key] = name.clone().into();
                row["current"] = json!(if projects {
                    current.as_ref() == Some(name)
                } else {
                    *name == id
                });
                rows.push(row);
            }
            rows.sort_by(|a, b| {
                b["current"]
                    .as_bool()
                    .cmp(&a["current"].as_bool())
                    .then(s(&a[key]).cmp(s(&b[key])))
            });
            Ok(json!(rows))
        }
    }
}

#[cfg(test)]
#[path = "config_cases.rs"]
mod config_cases;
