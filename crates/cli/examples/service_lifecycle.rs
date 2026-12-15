//! Exercise the real user supervisor only on an empty, disposable hosted runner.
//! Local tests substitute inert launchctl and systemctl recorders.
#[cfg(unix)]
use anyhow::{Context, Result, bail, ensure};
#[cfg(unix)]
use komnet_daemon::{Client, supervisor};
#[cfg(unix)]
use std::{
    env, fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
fn process(binary: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.env_clear();
    for key in [
        "HOME",
        "PATH",
        "USER",
        "TMPDIR",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "service fixture")
        .env("GIT_COMMITTER_NAME", "service fixture")
        .env("GIT_AUTHOR_EMAIL", "test@komnet.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@komnet.invalid");
    cmd
}
#[cfg(unix)]
fn checked(cmd: &mut Command) -> Result<String> {
    let out = cmd.output()?;
    ensure!(
        out.status.success(),
        "{:?} exited {}: {} {}",
        cmd.get_args().collect::<Vec<_>>(),
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?)
}

#[cfg(unix)]
struct Installed {
    binary: PathBuf,
    link: PathBuf,
    fixture: PathBuf,
    active: bool,
}
#[cfg(unix)]
impl Drop for Installed {
    fn drop(&mut self) {
        if self.active {
            let _ = process(&self.binary).args(["daemon", "uninstall"]).output();
        }
        if self
            .link
            .read_link()
            .as_ref()
            .is_ok_and(|v| v == &self.fixture)
        {
            let _ = fs::remove_file(&self.link);
        }
    }
}

#[cfg(unix)]
fn wait_for(home: &Path, mode: &str, mut predicate: impl FnMut(Option<u64>) -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let pid = Client::connect(home)
            .and_then(|mut c| c.ping())
            .ok()
            .and_then(|p| p["pid"].as_u64());
        if predicate(pid) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let log = fs::read_to_string(home.join("logs/daemon.log")).unwrap_or_default();
            bail!("timed out during {mode} with pid {pid:?} and daemon log {log}");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
fn main() -> Result<()> {
    ensure!(
        env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"),
        "requires an isolated GitHub-hosted CI runner"
    );
    let source = PathBuf::from(
        env::args_os()
            .nth(1)
            .context("pass the native executable")?,
    )
    .canonicalize()?;
    let reference = PathBuf::from(
        env::args_os()
            .nth(2)
            .context("pass the verified v2.0.0 executable")?,
    )
    .canonicalize()?;
    ensure!(
        checked(process(&reference).arg("--version"))?.trim() == "2.0.0",
        "expected the pinned previous release"
    );
    let temp = tempfile::Builder::new()
        .prefix("komnet-service-")
        .tempdir_in("/tmp")?;
    let home = supervisor::user_home()?;
    let kind = supervisor::kind();
    let unit = supervisor::unit_path(&home, kind);
    let link = home.join(".komnet");
    ensure!(
        home.is_absolute()
            && !unit.try_exists()?
            && !unit.is_symlink()
            && !link.try_exists()?
            && !link.is_symlink(),
        "the runner already has local Komnet data or a service"
    );
    let mut active = if kind == "launchd" {
        let uid = checked(process(Path::new("id")).arg("-u"))?;
        let mut cmd = process(Path::new("launchctl"));
        let domain = format!("gui/{}", uid.trim());
        checked(process(Path::new("launchctl")).args(["print-disabled", &domain]))?;
        cmd.args(["print", &format!("{domain}/{}", supervisor::LABEL)]);
        cmd
    } else {
        checked(process(Path::new("systemctl")).args(["--user", "show", "--property=Version"]))?;
        let mut cmd = process(Path::new("systemctl"));
        cmd.args(["--user", "is-active", "--quiet", "komnet.service"]);
        cmd
    };
    ensure!(
        !active.output()?.status.success(),
        "runner already has a service"
    );
    let remote = temp.path().join("remote.git");
    checked(
        process(Path::new("git"))
            .args(["init", "--bare", "--initial-branch=main"])
            .arg(&remote),
    )?;
    let fixture = temp.path().join("identity");
    fs::create_dir_all(fixture.join("logs"))?;
    symlink(&fixture, &link)?;
    let mut installed = Installed {
        binary: source.clone(),
        link,
        fixture,
        active: false,
    };
    checked(
        process(&reference)
            .args(["init", "--agent", "fixture", "--network", "team", "--repo"])
            .arg(&remote),
    )?;
    let mut previous = None;
    for (name, executable) in [
        ("v2-legacy", &reference),
        ("installed", &source),
        ("replacement", &source),
    ] {
        let binary = temp.path().join(name);
        fs::copy(executable, &binary)?;
        installed.active = true;
        let output = checked(process(&binary).args(["daemon", "install"]))?;
        ensure!(
            output.contains("installed and started"),
            "failed to start {kind}: {output}"
        );
        ensure!(
            fs::read_to_string(&unit)?.contains(name),
            "unit still points to an old binary"
        );
        wait_for(&installed.link, name, |pid| {
            pid.is_some() && pid != previous
        })?;
        let info: serde_json::Value =
            serde_json::from_str(&checked(process(&binary).args(["status", "--json"]))?)?;
        ensure!(
            info["mode"] == "daemon" && info["agentId"] == "fixture",
            "incorrect service home or direct fallback"
        );
        previous = info["daemon"]["pid"].as_u64();
        ensure!(
            previous.is_some() && active.output()?.status.success(),
            "{kind} did not own a live service"
        );
        println!(
            "{kind} {name} service running with PID {}",
            info["daemon"]["pid"]
        );
    }
    checked(process(&source).args(["daemon", "uninstall"]))?;
    ensure!(!unit.try_exists()?, "{kind} unit was not removed");
    let last_pid = i32::try_from(previous.context("missing last service PID")?)?;
    // The daemon removes its socket before joining workers. The supervisor
    // releases the registration separately, after the process has exited.
    wait_for(&installed.link, "uninstall", |pid| {
        pid.is_none() && !installed.link.join("daemon.sock").exists()
    })?;
    wait_for(&installed.link, "service process exit", |_| {
        // SAFETY: signal zero only checks the observed fixture PID for existence.
        (unsafe { libc::kill(last_pid, 0) }) == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    })?;
    wait_for(&installed.link, "supervisor deregistration", |_| {
        active.output().is_ok_and(|out| !out.status.success())
    })?;
    checked(process(&source).args(["daemon", "uninstall"]))?;
    ensure!(
        !unit.try_exists()?
            && !active.output()?.status.success()
            && !installed.link.join("daemon.sock").try_exists()?,
        "{kind} service still present after repeated uninstall"
    );
    installed.active = false;
    println!("{kind} removed service and repeated removal passed");
    Ok(())
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("Use packaging/windows.ps1 for the Windows service check")
}
