use super::*;
#[derive(Debug)]
pub struct Usage(pub String);
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Usage {}
pub struct Args {
    pub flags: V,
    pub words: Vec<String>,
    pub home: PathBuf,
}
impl Args {
    pub fn parse(args: &[String]) -> Result<Self> {
        let mut flags = json!({});
        let mut words = vec![];
        let mut iter = args.iter();
        while let Some(word) = iter.next() {
            if word == "--" {
                words.extend(iter.cloned());
                break;
            }
            if !word.starts_with('-') || word == "-" {
                words.push(word.clone());
                continue;
            }
            let arg = match word.as_str() {
                "-h" => "help",
                "-v" => "version",
                other => other
                    .strip_prefix("--")
                    .ok_or_else(|| Usage(format!("Unknown option '{word}'")))?,
            };
            let (key, inline) = arg
                .split_once('=')
                .map_or((arg, None), |(k, v)| (k, Some(v)));
            let multiple = match key {
                "as-human" | "free" | "mine" | "init" | "revoke" | "once" | "new-only" | "all"
                | "all-networks" | "live" | "away" | "drain" | "processed" | "check" | "direct"
                | "json" | "brief" | "version" | "help" => {
                    if inline.is_some() {
                        usage!("Option '--{key}' does not take an argument")
                    }
                    flags[key] = json!(true);
                    continue;
                }
                "mention" | "machine" | "tag" | "scope" | "ref" | "peer" | "capability"
                | "responsibility" | "constraint" | "help-with" => true,
                "repo" | "network" | "agent" | "tool" | "needs" | "priority" | "kind"
                | "reply-to" | "force-unsafe" | "limit" | "thread" | "since" | "room"
                | "reviewer" | "base" | "head" | "reply-budget" | "deadline" | "target"
                | "stale-after" | "ttl" | "title" | "purpose" | "role" | "mission" | "focus"
                | "workspace" | "interval" | "wait" => false,
                "home" | "notify" if words.first().is_some_and(|s| s == "daemon") => false,
                _ => usage!("Unknown option '--{key}'"),
            };
            let value = match inline {
                Some(v) => v,
                None => iter
                    .next()
                    .filter(|v| !v.starts_with('-'))
                    .ok_or_else(|| Usage(format!("Option '--{key} <value>' argument missing")))?
                    .as_str(),
            };
            if multiple {
                if !flags[key].is_array() {
                    flags[key] = json!([])
                }
                flags[key].as_array_mut().unwrap().push(json!(value))
            } else {
                flags[key] = json!(value)
            }
        }
        let home = flags["home"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_else(komnet_core::home);
        Ok(Self { flags, words, home })
    }
    pub fn opt(&self, k: &str) -> Option<&str> {
        self.flags[k].as_str()
    }
    pub fn pos(&self, i: usize) -> &str {
        self.words.get(i).map_or("", String::as_str)
    }
    pub fn has(&self, k: &str) -> bool {
        self.flags[k] == true
    }
    pub fn need(&self, i: usize, hint: &str) -> Result<&str> {
        self.words
            .get(i)
            .map(String::as_str)
            .ok_or_else(|| Usage(hint.into()).into())
    }
    pub fn required(&self, k: &str) -> Result<&str> {
        self.opt(k)
            .ok_or_else(|| Usage(format!("{} needs --{k}", self.pos(0))).into())
    }
    pub fn body(&self, i: usize, hint: &str) -> Result<String> {
        let b = self.words.get(i..).unwrap_or_default().join(" ");
        if b.is_empty() {
            usage!("{hint}")
        }
        Ok(b)
    }
    pub fn num(&self, k: &str) -> Result<Option<i64>> {
        self.opt(k)
            .map(|v| {
                v.parse()
                    .map_err(|_| Usage(format!("--{k} must be a number")).into())
            })
            .transpose()
    }
    pub fn seconds(&self, k: &str) -> Result<Option<f64>> {
        self.opt(k)
            .map(|v| {
                v.parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| Usage(format!("--{k} must be a number")).into())
            })
            .transpose()
    }
    pub fn room(&self, i: usize) -> Result<&str> {
        assert_room_id(self.need(i, &format!("{} needs a room", self.pos(0)))?)
    }
    pub fn json(&self, v: &V) -> Result<bool> {
        if self.has("json") {
            out!("{v:#}");
            Ok(true)
        } else {
            Ok(false)
        }
    }
    pub fn select_identity(&mut self) -> Result<()> {
        let cmd = self.pos(0);
        if matches!(
            cmd,
            "init" | "agent" | "setup" | "uninstall" | "mcp" | "daemon" | "doctor"
        ) {
            return Ok(());
        }
        let explicit = env::var_os("KOMNET_HOME").is_some();
        let asserted = self
            .opt("agent")
            .map(str::to_owned)
            .or_else(|| env::var("KOMNET_AGENT").ok());
        let root = registry(&self.home);
        if let Some(id) = asserted.filter(|x| !x.is_empty()) {
            assert_agent_id(&id)?;
            let candidate = root.join("agents").join(&id);
            let selected =
                if (!explicit || root == self.home) && candidate.join("config.yaml").exists() {
                    candidate
                } else {
                    self.home.clone()
                };
            let cfg = komnet_core::config(&selected)?;
            let actual = s(&cfg["agent"]["id"]);
            if actual != id {
                return Err(komnet_core::Failure(
                    "IDENTITY_MISMATCH",
                    format!(
                        "refusing to act as {actual} when {id} was asserted ({})",
                        selected.display()
                    ),
                )
                .into());
            }
            self.home = selected;
        } else if !explicit
            && matches!(
                cmd,
                "send" | "ask" | "answer" | "decide" | "task" | "review" | "claim" | "handshake"
            )
        {
            let rows = provisioned(&self.home)?;
            let ids = rows
                .iter()
                .filter(|r| Path::new(s(&r["home"])).join("config.yaml").exists())
                .map(|r| s(&r["id"]))
                .collect::<Vec<_>>();
            if !ids.is_empty() {
                let cfg = komnet_core::config(&self.home)?;
                return Err(komnet_core::Failure("AMBIGUOUS_IDENTITY",format!("'{cmd}' would act as {}. This machine also holds {}. Use --agent <id> or KOMNET_HOME.",s(&cfg["agent"]["id"]),ids.join(", "))).into());
            }
        }
        Ok(())
    }
}
pub fn registry(home: &Path) -> &Path {
    if let Some(p) = home.parent()
        && p.ends_with("agents")
    {
        p.parent().unwrap_or(home)
    } else {
        home
    }
}
pub fn provisioned(home: &Path) -> Result<Vec<V>> {
    let path = registry(home).join("agents");
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let mut rows = vec![];
    for d in fs::read_dir(path)? {
        let d = d?;
        if !d.file_type()?.is_dir() {
            continue;
        }
        let cfg = komnet_core::config(&d.path()).unwrap_or_default();
        rows.push(json!({"id":d.file_name().to_string_lossy(),"tool":cfg["agent"]["tool"],"network":cfg["defaultNetwork"],"home":d.path()}))
    }
    rows.sort_by(|a, b| s(&a["id"]).cmp(s(&b["id"])));
    Ok(rows)
}
