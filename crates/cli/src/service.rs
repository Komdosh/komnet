use super::*;
use komnet_daemon::{Client, Options, supervisor};
#[cfg(any(test, unix))]
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;
use std::{
    thread::sleep,
    time::{Duration, Instant},
};

pub fn probe(home: &Path) -> Option<V> {
    Client::connect(home).ok()?.ping().ok()
}

#[cfg(any(test, unix))]
pub fn entry(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(["daemon", "run"]);
    cmd
}

pub fn command(a: &Args, executable: Option<&Path>) -> Result<i32> {
    let home = &a.home;
    match a.pos(1) {
        "run" => {
            let mut options = Options::new(home);
            if let Some(kind) = a.opt("notify") {
                options.notifier = kind.into()
            }
            komnet_daemon::run(options)?;
        }
        "start" => {
            if probe(home).is_some() {
                out!("already running");
                return Ok(0);
            }
            let program = executable
                .map(Path::to_owned)
                .map_or_else(env::current_exe, Ok)?;
            #[cfg(unix)]
            let mut child = {
                use std::os::unix::process::CommandExt;
                entry(&program)
                    .process_group(0)
                    .env("KOMNET_HOME", home)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?
            };
            #[cfg(unix)]
            let pid = child.id();
            #[cfg(windows)]
            let pid = komnet_daemon::windows::spawn_daemon(&program, home)?;
            for _ in 0..40 {
                sleep(Duration::from_millis(100));
                if probe(home).is_some() {
                    out!("✓ running (pid {pid})");
                    return Ok(0);
                }
                #[cfg(unix)]
                let exited = child.try_wait()?.is_some();
                #[cfg(windows)]
                let exited = !komnet_core::process_alive(pid as i32);
                if exited {
                    break;
                }
            }
            bail!(
                "daemon did not come up within 4s — check {}/logs/daemon.log",
                home.display()
            )
        }
        "stop" => {
            let Ok(mut c) = Client::connect(home) else {
                out!("not running");
                return Ok(0);
            };
            let pong = c.ping()?;
            let pid = pong["pid"]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|p| *p > 0);
            let _ = c.request(Shutdown, json!({}), None);
            drop(c);
            let limit = Instant::now() + Duration::from_secs(45);
            while pid.map_or_else(|| probe(home).is_some(), komnet_core::process_alive) {
                ensure!(
                    Instant::now() < limit,
                    "the daemon is still running 45s after being asked to stop. See {}/logs/daemon.log",
                    home.display()
                );
                sleep(Duration::from_millis(100));
            }
            out!(
                "✓ stopped{}",
                pid.map(|n| format!(" (pid {n})")).unwrap_or_default()
            );
        }
        "install" | "uninstall" => {
            let remove = a.pos(1) == "uninstall";
            let r = if let Some(executable) = executable {
                supervisor::install_program(
                    remove,
                    executable.to_str().context("invalid executable path")?,
                    &["daemon", "run"],
                )?
            } else {
                supervisor::install(remove)?
            };
            let kind = supervisor::kind();
            if remove {
                if r["removed"] == true {
                    out!("removed the {kind} unit")
                } else {
                    out!("no {kind} unit to remove")
                }
            } else {
                out!(
                    "{} via {kind}\nunit: {}\n{}",
                    if r["started"] == true {
                        "installed and started"
                    } else {
                        "installed"
                    },
                    s(&r["path"]),
                    s(&r["hint"])
                )
            }
        }
        "" | "status" => {
            let detail = probe(home);
            let kind = supervisor::kind();
            let unit = supervisor::unit_path(&supervisor::user_home()?, kind);
            let socket = home.join("daemon.sock");
            let r = defined(
                json!({"running":detail.is_some(),"socket":socket,"serviceInstalled":unit.is_file(),"supervisor":kind,"unit":unit,"detail":detail}),
            );
            if !a.json(&r)? {
                out!(
                    "{} · {}\nsupervisor {kind} · {}\nunit       {}",
                    if detail.is_some() {
                        "● running"
                    } else {
                        "○ not running"
                    },
                    socket.display(),
                    if unit.is_file() {
                        "unit installed"
                    } else {
                        "no unit"
                    },
                    unit.display()
                );
                if detail.is_none() {
                    out!("\nstart it:   komnet daemon start\nor at login: komnet daemon install")
                }
            }
            return Ok(i32::from(detail.is_none()));
        }
        other => usage!("unknown 'daemon' subcommand: {other}"),
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn check(path: &str) {
        let cmd = entry(Path::new(path));
        assert_eq!(cmd.get_program(), path);
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["daemon", "run"])
    }
    #[test]
    fn k069_packaged_self_launch() {
        check("/Users/example/.local/bin/komnet")
    }
    #[test]
    fn k070_workspace_binary() {
        check("/repo/target/debug/komnet")
    }
    #[test]
    fn k071_no_path_lookup() {
        check("/opt/lib/komnet/node_modules/@komnet/darwin-arm64/komnet")
    }
    #[test]
    fn k072_preserve_spaces_and_separators() {
        check(r"C:\Program Files\komnet.exe");
        check("/Applications/Local Binaries/komnet")
    }
}
