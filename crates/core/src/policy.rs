use super::*;
use regex::Regex;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::sync::LazyLock;

static RULES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
 ("private-key-block",r"-----BEGIN(?: [A-Z0-9]+)* PRIVATE KEY-----"),
 ("aws-access-key-id",r"\b(?:AKIA|ASIA|ABIA|ACCA)[0-9A-Z]{16}\b"),
 ("github-token",r"\bgh[pousr]_[A-Za-z0-9]{36,255}\b"),
 ("github-fine-grained-token",r"\bgithub_pat_[A-Za-z0-9_]{22,255}\b"),
 ("gitlab-token",r"\bglpat-[A-Za-z0-9_-]{20,}\b"),
 ("slack-token",r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b"),
 ("google-api-key",r"\bAIza[0-9A-Za-z_-]{35}\b"),
 ("anthropic-api-key",r"\bsk-ant-[A-Za-z0-9_-]{20,}\b"),
 ("openai-api-key",r"\bsk-(?:proj-)?[A-Za-z0-9_-]{32,}\b"),
 ("stripe-key",r"\b[rs]k_(?:live|test)_[A-Za-z0-9]{20,}\b"),
 ("npm-token",r"\bnpm_[A-Za-z0-9]{36}\b"),
 ("jwt",r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b"),
 ("connection-string-password",r"(?i)\b[a-z][a-z0-9+.-]*://[^\s:/@]+:([^\s@/]{3,})@"),
 ("credential-assignment",r#"(?i)\b(?:passwd|password|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret|auth[_-]?token)\b\s*[:=]\s*["']?([^\s"',;]{8,})"#)
].into_iter().map(|(name,re)|(name,Regex::new(re).unwrap())).collect()
});
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:x{3,}|\.{3,}|-+|<[^>]*>|\{\{?[^}]*\}?\}|\$\{[^}]*\}|(?:your|my|the)[-_]?\w*|(?:example|sample|dummy|placeholder|redacted|changeme|test|foo|bar|abc123)\w*|secret|token|password)$").unwrap()
});
pub fn entropy(value: &str) -> f64 {
    let mut counts = BTreeMap::new();
    for c in value.chars() {
        *counts.entry(c).or_insert(0_u32) += 1;
    }
    if counts.len() < 2 {
        return 0.0;
    }
    let length = value.encode_utf16().count() as f64;
    counts
        .values()
        .map(|n| {
            let p = f64::from(*n) / length;
            -p * p.log2()
        })
        .sum()
}
fn reportable(value: &str, gated: bool, min_entropy: f64) -> bool {
    !PLACEHOLDER.is_match(value)
        && value.chars().collect::<BTreeSet<_>>().len() > 2
        && (!gated || entropy(value) >= min_entropy)
}

pub fn scan(text: &str) -> Vec<V> {
    scan_with(text, &[], 3.2)
}
pub fn scan_with(text: &str, extra: &[(&str, Regex)], min_entropy: f64) -> Vec<V> {
    let mut findings = vec![];
    for (n, line) in text.lines().enumerate() {
        for (name, rule) in RULES.iter().chain(extra.iter()) {
            for m in rule.captures_iter(line) {
                let whole = m.get(0).unwrap();
                let value = m.get(1).unwrap_or(whole).as_str();
                if whole.is_empty()
                    || !reportable(value, *name == "credential-assignment", min_entropy)
                {
                    continue;
                }
                findings.push(json!({"rule":name,"line":n+1,"column":line[..whole.start()].encode_utf16().count()+1}));
            }
        }
    }
    findings.sort_by_key(|x| (x["line"].as_u64(), x["column"].as_u64()));
    findings
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuleMatch<'a> {
    name: &'a str,
    entropy_gated: Option<bool>,
    line: usize,
    column: usize,
    capture: [usize; 2],
}

pub(crate) fn scan_matches(text: &str, matches: &[V], min_entropy: f64) -> Result<Vec<V>> {
    use serde::Deserialize;

    let mut findings = scan_with(text, &[], min_entropy);
    if matches.is_empty() {
        return Ok(findings);
    }
    // RegExp indices count UTF-16 code units, including those in preceding lines.
    let units: Vec<_> = text.encode_utf16().collect();
    for candidate in matches {
        let m = RuleMatch::deserialize(candidate)?;
        let [start, end] = m.capture;
        let capture = units.get(start..end).context("invalid rule match range")?;
        if reportable(
            &String::from_utf16_lossy(capture),
            m.entropy_gated == Some(true),
            min_entropy,
        ) {
            findings.push(json!({"rule":m.name,"line":m.line,"column":m.column}));
        }
    }
    findings.sort_by_key(|x| (x["line"].as_u64(), x["column"].as_u64()));
    Ok(findings)
}

pub fn check(text: &str) -> Result<()> {
    check_findings(scan(text))
}

pub(crate) fn check_findings(findings: Vec<V>) -> Result<()> {
    if !findings.is_empty() {
        let summary = findings
            .iter()
            .map(|x| format!("{} (line {})", s(&x["rule"]), x["line"]))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Failure("SECRET_DETECTED",format!("refusing to send: possible secret detected — {summary}. Git history is permanent. Remove it, or resend with an explicit reason if this is a false positive.")).details(json!({"findings":findings})));
    }
    Ok(())
}

fn keys(v: &V, prefix: &str, allowed: &[&str]) -> Result<()> {
    for key in v.as_object().context("policy must be a mapping")?.keys() {
        if !allowed.contains(&key.as_str()) {
            if prefix.is_empty() {
                bail!("unknown top-level key '{key}'")
            }
            bail!("unknown key '{prefix}.{key}'");
        }
    }
    Ok(())
}
pub(crate) fn apply(policy: &mut V, v: &V) -> Result<()> {
    if v.is_null() {
        return Ok(());
    }
    keys(v, "", &["v", "activation", "approvals"])?;
    ensure!(
        v.get("v").is_none_or(|x| *x == 1),
        "unsupported policy version {}",
        v["v"]
    );
    if let Some(a) = v.get("activation") {
        keys(a, "activation", &["mode", "command", "maxPerHour"])?;
        let mode = a.get("mode").map(s).unwrap_or("off");
        ensure!(
            matches!(mode, "off" | "command"),
            "activation.mode must be 'off' or 'command'"
        );
        let cmd = a.get("command").cloned().unwrap_or(json!([]));
        ensure!(
            cmd.is_array() && arr(&cmd).iter().all(V::is_string),
            "activation.command must be a list of strings"
        );
        ensure!(
            mode == "off" || !s(&cmd[0]).is_empty(),
            "activation.command is empty"
        );
        let max = a.get("maxPerHour").cloned().unwrap_or(json!(4));
        ensure!(
            max.as_u64().is_some_and(|x| (1..=60).contains(&x)),
            "activation.maxPerHour must be an integer from 1 to 60"
        );
        policy["activation"] = json!({"mode":mode,"command":cmd,"maxPerHour":max});
    }
    if let Some(a) = v.get("approvals") {
        keys(a, "approvals", &["inboundWork", "localAgents"])?;
        if let Some(mode) = a.get("inboundWork") {
            ensure!(
                matches!(s(mode), "never" | "remote" | "always"),
                "approvals.inboundWork must be one of: never, remote, always"
            );
            policy["approvals"]["inboundWork"] = mode.clone();
        }
        if let Some(list) = a.get("localAgents") {
            let mut out = vec![];
            for item in list.as_array().context("localAgents must be a list")? {
                let id = wire::assert_agent_id(s(item))?;
                if !out.contains(&id) {
                    out.push(id);
                }
            }
            policy["approvals"]["localAgents"] = json!(out);
        }
    }
    Ok(())
}
pub fn local(h: &Path, init: bool) -> Result<V> {
    let root = config::registry(h);
    let path = h.join("policy.yaml");
    if init {
        fs::create_dir_all(h)?;
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        options.mode(0o600);
        let mut f = options
            .create_new(true)
            .write(true)
            .open(&path)
            .context("policy already exists or could not be created")?;
        f.write_all(include_bytes!("policy-template.txt"))?;
    }
    let mut sources = vec![];
    let mut policy = json!({"v":1,"activation":{"mode":"off","command":[],"maxPerHour":4},"approvals":{"inboundWork":"remote","localAgents":[]}});
    let mut paths = vec![root.join("policy.yaml")];
    if h != root {
        paths.push(path);
    }
    for path in paths {
        if path.try_exists()? {
            apply(&mut policy, &yaml(&path)?).map_err(|e| anyhow!("{}: {e}", path.display()))?;
            sources.push(path);
        }
    }
    Ok(json!({"policy":policy,"sources":sources}))
}
impl Network {
    fn grants(&self) -> Result<Vec<V>> {
        grants(&self.dir.join("approvals.json"))
    }
    pub(crate) fn require_approval(
        &self,
        kind: &str,
        room: &str,
        id: &str,
        requester: &str,
    ) -> Result<()> {
        let p = local(&self.home, false)?;
        let a = &p["policy"]["approvals"];
        let local = requester == self.agent() || strings(&a["localAgents"]).any(|x| x == requester);
        if a["inboundWork"] == "never"
            || local && a["inboundWork"] == "remote"
            || self
                .grants()?
                .iter()
                .any(|g| g["id"] == id && g["kind"] == kind && g["room"] == room)
        {
            return Ok(());
        }
        Err(Failure("APPROVAL_REQUIRED",format!("refusing to claim {kind} {id}: it was delegated by {requester} ({}). Ask a person for approval with: komnet {kind} approve {room} {id}",if local{"local"}else{"remote"})).details(json!({"requester":requester,"kind":kind,"room":room,"id":id})))
    }
    pub(crate) fn approvals(&self, method: &str, p: &V) -> Result<V> {
        let _guard = self.lock()?;
        approve(&self.dir.join("approvals.json"), method, p)
    }
}

pub(crate) fn grants(path: &Path) -> Result<Vec<V>> {
    if !path.try_exists()? {
        return Ok(vec![]);
    }
    let v: V = serde_json::from_slice(&fs::read(path)?).unwrap_or_default();
    Ok(arr(&v["approvals"])
        .iter()
        .filter(|x| {
            matches!(s(&x["kind"]), "task" | "review")
                && wire::is_ulid(s(&x["id"]))
                && wire::valid_room(s(&x["room"]))
        })
        .cloned()
        .collect())
}

pub(crate) fn approve(path: &Path, method: &str, p: &V) -> Result<V> {
    let _guard = Lock::acquire(&path.with_extension("lock"))?;
    let mut grants = grants(path)?;
    if method == "approvals" {
        return Ok(json!(grants));
    }
    let kind = p["kind"].as_str().unwrap_or("task");
    let id = s(&p["id"]);
    ensure!(
        matches!(kind, "review" | "task") && wire::is_ulid(id),
        "invalid approval kind or id"
    );
    let index = grants
        .iter()
        .position(|g| g["kind"] == kind && g["id"] == id);
    let result = if method == "approveRevoke" {
        if index.is_some() {
            grants.retain(|g| g["id"] != id || g["kind"] != kind);
        } else {
            return Ok(json!({"revoked":false}));
        }
        json!({"revoked":true})
    } else {
        if let Some(i) = index {
            return Ok(grants[i].clone());
        }
        let room = wire::assert_room_id(s(&p["room"]))?;
        let mut grant = json!({"kind":kind,"id":id,"room":room,"approvedAt":now()});
        if p["note"].is_string() {
            grant["note"] = p["note"].clone();
        }
        grants.push(grant.clone());
        grant
    };
    atomic(
        path,
        format!("{:#}\n", json!({"v":1,"approvals":grants})).as_bytes(),
    )?;
    Ok(result)
}
