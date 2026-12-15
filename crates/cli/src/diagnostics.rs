use super::*;
use komnet_core::git;

fn concise(value: &str) -> String {
    komnet_core::concise_failure(value)
        .chars()
        .take(160)
        .collect()
}
fn ssh_host(remote: &str) -> Option<&str> {
    if let Some(url) = remote.strip_prefix("ssh://") {
        return url.split_once('/').map(|(host, _)| host);
    }
    let (host, _) = remote.split_once(':')?;
    if !host.contains('/') && host.contains('@') {
        Some(host)
    } else {
        None
    }
}
fn lock_warning(h: &V) -> String {
    let pid = h["pid"].as_i64().unwrap_or_default();
    if pid <= 0 {
        return "the network lock file is empty or unreadable".into();
    }
    match h["alive"].as_bool() {
        Some(true) => format!(
            "the network lock was recorded by pid {pid} before this machine last booted; that pid now belongs to another process"
        ),
        Some(false) => {
            format!("the network lock was left by pid {pid}, which is no longer running")
        }
        None => format!(
            "the network lock was taken by pid {pid} on {}",
            s(&h["host"])
        ),
    }
}
fn inspect(id: &str, r: &V) -> Vec<String> {
    let mut failures = vec![];
    for lock in arr(&r["gitLocks"]).iter().filter(|l| l["stale"] == true) {
        failures.push(format!("{id}: stale git lock {} ({} bytes) — git refuses every write it guards\n  fix: the next sync removes abandoned locks",s(&lock["path"]),lock["bytes"]))
    }
    for tree in arr(&r["worktrees"]) {
        failures.push(format!("{id}: the {} worktree {}has uncommitted changes left by an interrupted write: {}\n  fix: inspect the local transport, then run komnet sync",s(&tree["label"]),if tree["detached"]==true{"is stuck mid-rebase and "}else{""},names(&tree["dirty"])))
    }
    let lock = &r["networkLock"];
    if lock["stale"] != true
        && lock["alive"] == true
        && lock["ageMs"].as_i64().unwrap_or_default() >= 600000
    {
        failures.push(format!("{id}: the network lock has been held by pid {} for {}s — sync, send and answer all wait behind it\n  fix: if the process is a komnet daemon, restart it: komnet daemon stop && komnet daemon start",lock["pid"],lock["ageMs"].as_i64().unwrap_or_default()/1000))
    }
    if let Some(reason) = r["health"]["reason"].as_str() {
        failures.push(format!("{id}: the last sync failed: {reason}\n  fix: repair the transport, then run 'komnet sync' to confirm"))
    }
    failures
}

pub fn doctor(a: &Args) -> Result<i32> {
    let cfg = komnet_core::config(&a.home)?;
    let mut problems = 0;
    let version = git(&env::current_dir()?, &["--version"]).unwrap_or_default();
    let mut digits = version.split('.');
    let major = digits
        .next()
        .and_then(|s| s.split_whitespace().next_back()?.parse::<u32>().ok())
        .unwrap_or_default();
    let minor = digits
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or_default();
    if (major, minor) >= (2, 42) {
        out!("✓ git {major}.{minor}")
    } else {
        problems += 1;
        out!("✗ git not found or too old\n  fix: install git 2.42+")
    }
    let nets = cfg["networks"].as_object().context("missing networks")?;
    if nets.is_empty() {
        problems += 1;
        out!("✗ no networks configured\n  fix: komnet init --repo <url>")
    } else {
        out!(
            "✓ config at {}/config.yaml ({} network(s))",
            a.home.display(),
            nets.len()
        )
    }
    for (id, net) in nets {
        let dir = a.home.join("networks").join(id);
        let remote = s(&net["remote"]);
        let mut failures = vec![];
        let mut rooms = 0;
        for _ in 0..3 {
            match git(
                &dir.join("git"),
                &["ls-remote", "--heads", "--", remote, "refs/heads/room/*"],
            ) {
                Ok(text) => rooms = text.lines().count(),
                Err(e) => failures.push(concise(&e.to_string())),
            }
        }
        match failures.len() {
            0 => out!("✓ {id} → {remote}: reachable (3/3), {rooms} room branch(es)"),
            3 => {
                problems += 1;
                failures.dedup();
                out!(
                    "✗ {id} → {remote}: unreachable (0/3) — {}",
                    failures.join(" · ")
                );
                if let Some(host) = ssh_host(remote) {
                    out!("  fix: check the SSH identity for {host}")
                } else {
                    out!("  fix: check the URL and your network")
                }
            }
            count => out!(
                "! {id} → {remote}: INTERMITTENT — reachable {}/3\n  failing probes said: {}",
                3 - count,
                failures.join(" · ")
            ),
        }
        for room in arr(&net["subscriptions"]).iter().map(s) {
            if git(
                &dir.join("rooms").join(room),
                &["rev-parse", "--is-inside-work-tree"],
            )
            .is_ok_and(|v| v == "true")
            {
                out!("✓ {id}/{room}: worktree healthy")
            } else {
                problems += 1;
                out!("✗ {id}/{room}: worktree missing or broken\n  fix: komnet room join {room}")
            }
        }
        if let Ok(profile) = komnet_core::dispatch(&a.home, Some(id), "profileGet", &json!({})) {
            if arr(&profile["responsibilities"]).is_empty() {
                out!(
                    "! {id}: this agent's card is blank — peers cannot tell what you cover\n  komnet profile update --role '<what you do>' --responsibility '<repo or domain you own>'"
                )
            } else {
                out!("✓ {id}: this agent's card says what it is for")
            }
        }
        match komnet_core::dispatch(&a.home, Some(id), "doctor", &json!({})) {
            Err(e) => {
                problems += 1;
                out!("✗ {id}: could not inspect the local transport: {e}")
            }
            Ok(r) => {
                let issues = inspect(id, &r);
                problems += issues.len();
                for issue in &issues {
                    out!("✗ {issue}")
                }
                if r["networkLock"]["stale"] == true {
                    out!(
                        "! {id}: {}\n  harmless: the next komnet command that needs it removes it",
                        lock_warning(&r["networkLock"])
                    )
                }
                for f in arr(&r["sealFailures"]) {
                    out!(
                        "! {id}/{}: sealing has failed {} time(s) since {}: {}\n  retry after {}, or now: komnet seal {}",
                        s(&f["roomId"]),
                        f["failures"],
                        s(&f["since"]),
                        s(&f["reason"]),
                        s(&f["retryAt"]),
                        s(&f["roomId"])
                    )
                }
                if issues.is_empty() {
                    out!(
                        "✓ {id}: transport clean — no stale git locks, interrupted writes or wedged lock"
                    )
                }
            }
        }
    }
    if service::probe(&a.home).is_some() {
        out!("✓ daemon running — messages arrive continuously")
    } else {
        out!(
            "! daemon not running\n  nothing accumulates while your agent is closed and no notifications fire; start it with 'komnet daemon start'"
        )
    }
    if problems == 0 {
        out!("\nno problems found")
    } else {
        out!("\n{problems} problem(s) found")
    }
    Ok(i32::from(problems > 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn k073_git_detail() {
        assert_eq!(
            concise(
                "git -c protocol.version=2 ls-remote failed (128): Permission denied (publickey).\nfatal: Could not read from remote repository."
            ),
            "Permission denied (publickey)."
        )
    }
    #[test]
    fn k074_skip_preamble() {
        assert_eq!(
            concise(
                "git fetch origin failed (128): fatal: Could not read from remote repository.\nbanner exchange: Broken pipe"
            ),
            "banner exchange: Broken pipe"
        )
    }
    #[test]
    fn k075_preamble_fallback() {
        assert_eq!(
            concise("git push failed (128): fatal: Could not read from remote repository."),
            "fatal: Could not read from remote repository."
        )
    }
    #[test]
    fn k076_quoted() {
        assert_eq!(
            concise("git failed (128): server said: fatal: Could not read from remote"),
            "server said: fatal: Could not read from remote"
        )
    }
    #[test]
    fn k077_unwrapped() {
        assert_eq!(
            concise("host key verification failed"),
            "host key verification failed"
        )
    }
    #[test]
    fn k078_bound() {
        assert_eq!(concise(&"x".repeat(900)).len(), 160)
    }
    #[test]
    fn k079_non_error() {
        for v in [V::Null, json!("plain string"), json!(false)] {
            assert_eq!(concise(&v.to_string()), v.to_string())
        }
    }
    #[test]
    fn k080_scp() {
        assert_eq!(ssh_host("git@host:org/name.git"), Some("git@host"))
    }
    #[test]
    fn k081_ssh() {
        assert_eq!(
            ssh_host("ssh://git@host:2222/org/repo.git"),
            Some("git@host:2222")
        )
    }
    #[test]
    fn k082_other() {
        for s in ["https://host/name", "/srv/repo", "../repo", "file:///tmp/x"] {
            assert_eq!(ssh_host(s), None)
        }
    }
    #[test]
    fn k109_live_holder() {
        let issues = inspect(
            "x",
            &json!({"networkLock":{"pid":42,"ageMs":7200000,"alive":true,"stale":false}}),
        );
        assert!(issues[0].contains("held by pid 42 for"));
        assert!(issues[0].contains("daemon stop"))
    }
    #[test]
    fn k110_preboot() {
        let h = json!({"pid":42,"alive":true,"ageMs":7200000,"stale":true});
        assert!(inspect("x", &json!({"networkLock":h})).is_empty());
        assert!(lock_warning(&h).contains("pid 42 before this machine last booted"))
    }
    #[test]
    fn k111_remote_holder() {
        let message = lock_warning(&json!({"pid":42,"alive":null,"host":"elsewhere.invalid"}));
        assert!(message.contains("pid 42 on elsewhere.invalid"));
        assert!(!message.contains("no longer running"))
    }
}
