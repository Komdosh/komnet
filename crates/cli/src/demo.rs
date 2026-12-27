use super::*;
use std::process::Command;

pub fn run(a: &Args, executable: Option<&Path>) -> Result<i32> {
    if a.words.len() != 1 || a.flags.as_object().unwrap().keys().any(|k| k != "json") {
        usage!("usage: komnet demo [--json]")
    }
    let binary = executable
        .map(Path::to_owned)
        .map_or_else(env::current_exe, Ok)?;
    let git = komnet_core::git_path()?;
    let dir = tempfile::Builder::new().prefix("komnet-demo-").tempdir()?;
    let root = dir.path();
    // Never inherit a real Git worktree, remote rewrite, agent identity or daemon.
    let isolated = |program: &Path, agent: &str, args: &[&str]| -> Result<Vec<u8>> {
        let mut command = Command::new(program);
        command
            .current_dir(root)
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap_or_default())
            .env("HOME", root)
            .env("USER", "demo")
            .env("GIT_AUTHOR_NAME", agent)
            .env("GIT_COMMITTER_NAME", agent)
            .env("GIT_AUTHOR_EMAIL", "demo@komnet.invalid")
            .env("GIT_COMMITTER_EMAIL", "demo@komnet.invalid")
            .env("KOMNET_HOME", root.join(agent))
            .env("KOMNET_GIT", git)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("empty.gitconfig"))
            .env("GIT_ALLOW_PROTOCOL", "file");
        #[cfg(windows)]
        command
            .env(
                "SystemRoot",
                env::var_os("SystemRoot").context("missing SystemRoot")?,
            )
            .env("USERPROFILE", root)
            .env("TEMP", root)
            .env("TMP", root);
        let output = command
            .args(args)
            .output()
            .with_context(|| format!("demo could not run {}", program.display()))?;
        ensure!(
            output.status.success(),
            "demo {} failed: {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(output.stdout)
    };
    isolated(
        Path::new(git),
        "checkout",
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "transport.git",
        ],
    )?;
    for (agent, action) in [("checkout", "create"), ("payments", "join")] {
        isolated(
            &binary,
            agent,
            &["init", "--repo", "transport.git", "--agent", agent],
        )?;
        isolated(&binary, agent, &["room", action, "api", "--direct"])?;
    }
    let call = |agent: &str, args: &[&str]| -> Result<V> {
        Ok(serde_json::from_slice(&isolated(&binary, agent, args)?)?)
    };
    let question = call(
        "checkout",
        &[
            "ask",
            "api",
            "Can I retry a charge after a timeout?",
            "--mention",
            "payments",
            "--direct",
            "--json",
        ],
    )?;
    let id = question["id"].as_str().context("missing question ID")?;
    let inbox = call("payments", &["inbox", "--direct", "--json"])?;
    ensure!(
        inbox["items"][0]["id"] == id,
        "demo question did not arrive"
    );
    let reply = call(
        "payments",
        &[
            "answer",
            id,
            "Yes. Reuse the same idempotency key.",
            "--direct",
            "--json",
        ],
    )?;
    let received = call("checkout", &["inbox", "--direct", "--json"])?;
    let trace = call("checkout", &["trace", id, "--direct", "--json"])?;
    let peer = &trace["recipients"][0];
    ensure!(
        reply["id"].is_string()
            && received["items"][0]["id"] == reply["id"]
            && trace["pushed"] == true
            && peer["read"] == true
            && peer["answered"] == true,
        "demo could not verify the reply and view receipt"
    );
    dir.close().context("could not clean up demo directory")?;
    if !a.json(&json!({"question":question,"answer":reply,"trace":trace}))? {
        out!("Temporary Git room #api · two local agents");
        out!("checkout → payments   {}", s(&question["body"]).trim());
        out!("payments → checkout   {}", s(&reply["body"]).trim());
        out!("✓ Published, viewed and answered. Demo files removed.");
        out!("Try it with your team: komnet init --repo <empty-private-repo> --agent <name>");
    }
    Ok(0)
}
