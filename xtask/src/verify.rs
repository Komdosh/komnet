use crate::{archive, capture, git, run, version};
use anyhow::{Context, Result, ensure};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn cargo(action: &str, node: bool) -> Command {
    let mut command = Command::new("cargo");
    command.args([action, "--locked", "--workspace", "--all-features"]);
    if !node {
        command.args(["--exclude", "komnet-node"]);
    }
    command
}

fn tests(node: bool, partial: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::create_dir_all("dist-bin")?;
    let log_path = "dist-bin/rust-tests.log";
    let mut log = fs::File::create(log_path)?;
    let binary = fs::canonicalize("dist-bin/komnet")?;
    let mut cmd = cargo("test", node);
    cmd.env("KOMNET_BIN", &binary)
        .env("KOMNET_HOME", dir.path().join(".komnet"))
        .env("CODEX_HOME", dir.path().join(".codex"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("KOMNET_AGENT")
        .env_remove("KOMNET_NETWORK")
        .env_remove("KOMNET_SESSION")
        .env_remove("KOMNET_MACHINE_ID");
    let mut child = cmd
        .args(["--", "--format", "pretty", "--color", "never"])
        .stdout(Stdio::piped())
        .spawn()?;
    for line in BufReader::new(child.stdout.take().context("missing test output")?).lines() {
        let line = line?;
        println!("{line}");
        writeln!(log, "{line}")?;
    }
    ensure!(
        child.wait()?.success(),
        "cargo test failed (see {log_path})"
    );
    let mut ledger = Command::new("cargo");
    ledger.args([
        "run",
        "--locked",
        "-p",
        "komnet-compat",
        "--",
        "ledger",
        log_path,
    ]);
    if partial {
        ledger.arg("--partial");
    }
    run(&mut ledger)
}

fn docs() -> Result<()> {
    let pattern = regex::Regex::new(r"\]\(([^) #]+)(?:#[^)]*)?\)")?;
    for source in git(&["ls-files", "*.md"])?.lines() {
        let path = Path::new(source);
        let text = fs::read_to_string(path)?;
        let mut code = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                code = !code;
            }
            if code {
                continue;
            }
            for cap in pattern.captures_iter(line) {
                let relative = &cap[1];
                if !relative.contains(':') && !relative.starts_with('/') && !relative.contains('$')
                {
                    ensure!(
                        path.parent()
                            .unwrap_or(Path::new("."))
                            .join(relative)
                            .exists(),
                        "broken link in {source}: {relative}"
                    );
                }
            }
        }
    }
    Ok(())
}

pub fn verify(node: bool, partial: bool) -> Result<()> {
    let git_version = capture(Command::new("git").arg("--version"))?;
    let mut numbers = git_version
        .trim()
        .strip_prefix("git version ")
        .context("unknown git version")?
        .split('.');
    let major: u32 = numbers.next().context("missing Git major")?.parse()?;
    let minor: u32 = numbers.next().context("missing Git minor")?.parse()?;
    ensure!((major, minor) >= (2, 42), "Git 2.42+ required");
    println!("{git_version}");
    run(Command::new("cargo").args(["fmt", "--all", "--", "--check"]))?;
    run(cargo("clippy", node).args(["--all-targets", "--", "-D", "warnings"]))?;
    version::verify(None)?;
    version::verify_changelog(&fs::read_to_string("CHANGELOG.md")?)?;
    docs()?;
    if !partial {
        crate::cutover::guard_at(Path::new("."))?;
    }
    run(Command::new("shellcheck").args(["-s", "sh", "install.sh"]))?;
    archive::build_binary()?;
    run(cargo("doc", node)
        .arg("--no-deps")
        .env("RUSTDOCFLAGS", "-D warnings"))?;
    tests(node, partial)
}
