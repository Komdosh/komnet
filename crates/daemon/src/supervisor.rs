use anyhow::{Context, Result, bail};
use serde_json::{Value as V, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};
pub const LABEL: &str = "dev.komnet.daemon";
pub fn kind() -> &'static str {
    if cfg!(windows) {
        "startup"
    } else if cfg!(target_os = "macos") {
        "launchd"
    } else {
        "systemd"
    }
}
pub fn unit_path(home: &Path, kind: &str) -> PathBuf {
    if kind == "startup" {
        return env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Roaming"))
            .join("Microsoft/Windows/Start Menu/Programs/Startup/dev.komnet.daemon.lnk");
    }
    home.join(if kind == "launchd" {
        "Library/LaunchAgents/dev.komnet.daemon.plist"
    } else {
        ".config/systemd/user/komnet.service"
    })
}
fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c))
    {
        return s.to_owned();
    }
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
            .replace('\n', "\\n")
    )
}
pub fn render_unit(kind: &str, program: &str, args: &[&str], home: &Path) -> Result<String> {
    let argv = std::iter::once(program).chain(args.iter().copied());
    match kind {
        "startup" => Ok(json!({"target":program,"arguments":args}).to_string()),
        "launchd" => {
            let values = argv
                .map(|arg| format!("    <string>{}</string>", xml(arg)))
                .collect::<Vec<_>>()
                .join("\n");
            let log = xml(&home.join(".komnet/logs").to_string_lossy());
            Ok(format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
{values}
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key>
  <dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Background</string>
  <key>StandardOutPath</key><string>{log}/daemon.out.log</string>
  <key>StandardErrorPath</key><string>{log}/daemon.err.log</string>
</dict>
</plist>
"#
            ))
        }
        "systemd" => Ok(format!(
            "[Unit]\nDescription=komnet daemon\nDocumentation=https://github.com/Komdosh/komnet\nAfter=network-online.target\n\n[Service]\nType=simple\nExecStart={}\nRestart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
            argv.map(quote).collect::<Vec<_>>().join(" ")
        )),
        _ => bail!("no supervisor integration for {kind}"),
    }
}
pub fn user_home() -> Result<PathBuf> {
    env::home_dir().context("missing user home directory")
}
pub fn install(uninstall: bool) -> Result<V> {
    let binary = env::current_exe()?;
    install_program(
        uninstall,
        binary.to_str().context("invalid executable path")?,
        &["daemon", "run"],
    )
}
#[cfg(any(test, unix))]
fn bootstrap_launchd(replacing: bool, mut start: impl FnMut() -> bool) -> bool {
    // launchctl can acknowledge bootout before the previous process releases
    // the label. Retry only the bootstrap, never unload a successful replacement.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if start() {
            return true;
        }
        if !replacing || std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[cfg(windows)]
pub fn install_program(uninstall: bool, program: &str, args: &[&str]) -> Result<V> {
    let home = user_home()?;
    let path = unit_path(&home, kind());
    let removed = path.try_exists()?;
    if uninstall {
        if removed {
            fs::remove_file(&path)?;
        }
        return Ok(json!({"kind":kind(),"removed":removed}));
    }
    fs::create_dir_all(path.parent().unwrap())?;
    // WScript writes a Unicode shortcut. Pass paths and argv as data only.
    let mut args = args.to_vec();
    let daemon = args == ["daemon", "run"];
    if daemon {
        args[1] = "start";
    }
    let unit = render_unit(kind(), program, &args, &home)?;
    let shell = PathBuf::from(env::var_os("SystemRoot").context("SystemRoot missing")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let status = Command::new(shell)
        .args([
            "-NonInteractive",
            "-NoProfile",
            "-Command",
            r#"
$ErrorActionPreference='Stop'
$unit=ConvertFrom-Json $env:KOMNET_UNIT
$link=(New-Object -ComObject WScript.Shell).CreateShortcut($env:KOMNET_LINK)
$link.TargetPath=$unit.target
$link.Arguments=($unit.arguments | ForEach-Object {
    '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}) -join ' '
$link.WindowStyle=7
$link.Save()
"#,
        ])
        .env("KOMNET_UNIT", unit)
        .env("KOMNET_LINK", &path)
        .status()?;
    anyhow::ensure!(
        status.success() && path.is_file(),
        "could not create the user Startup shortcut"
    );
    let started = daemon
        && Command::new(program)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success());
    Ok(
        json!({"kind":kind(),"path":path,"started":started,"hint":"Starts at sign-in. Use komnet daemon stop to stop the current daemon."}),
    )
}

#[cfg(unix)]
pub fn install_program(uninstall: bool, program: &str, args: &[&str]) -> Result<V> {
    let home = user_home()?;
    let kind = kind();
    let path = unit_path(&home, kind);
    let replacing = !uninstall && path.is_file();
    if !uninstall {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::create_dir_all(home.join(".komnet/logs"))?;
        let data = render_unit(kind, program, args, &home)?;
        fs::write(&path, data)?;
    }
    let ok = |cmd: &str, args: &[&str]| {
        Command::new(cmd)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    let started = if kind == "launchd" {
        // SAFETY: getuid needs no arguments and has no failure condition.
        let user = format!("gui/{}", unsafe { libc::getuid() });
        let stopped = ok("launchctl", &["bootout", &format!("{user}/{LABEL}")]);
        !uninstall
            && bootstrap_launchd(replacing || stopped, || {
                ok("launchctl", &["bootstrap", &user, &path.to_string_lossy()])
            })
    } else if uninstall {
        ok(
            "systemctl",
            &["--user", "disable", "--now", "komnet.service"],
        );
        false
    } else {
        // enable --now starts an inactive service, but keeps an active daemon
        // running its old executable. Explicitly restart on replacement.
        let running = replacing
            && ok(
                "systemctl",
                &["--user", "is-active", "--quiet", "komnet.service"],
            );
        ok("systemctl", &["--user", "daemon-reload"])
            && if running {
                ok("systemctl", &["--user", "enable", "komnet.service"])
                    && ok("systemctl", &["--user", "restart", "komnet.service"])
            } else {
                ok(
                    "systemctl",
                    &["--user", "enable", "--now", "komnet.service"],
                )
            }
    };
    if uninstall {
        let removed = path.try_exists()?;
        if removed {
            fs::remove_file(&path)?
        }
        if kind == "systemd" {
            ok("systemctl", &["--user", "daemon-reload"]);
        }
        Ok(json!({"kind":kind,"removed":removed}))
    } else {
        let hint = if !started {
            "unit written, but starting it failed"
        } else if kind == "launchd" {
            "launchctl bootout gui/$(id -u)/dev.komnet.daemon   # to stop"
        } else {
            "systemctl --user status komnet.service"
        };
        Ok(json!({"kind":kind,"path":path,"started":started,"hint":hint}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn render(kind: &str) -> String {
        render_unit(
            kind,
            "/opt/komnet",
            &["daemon", "run", "/tmp/a&b<c>"],
            Path::new("/test"),
        )
        .unwrap()
    }
    #[test]
    fn launchd_retries_a_busy_label_only_on_replacement() {
        let mut calls = 0;
        assert!(!bootstrap_launchd(false, || {
            calls += 1;
            false
        }));
        assert_eq!(calls, 1);
        assert!(bootstrap_launchd(true, || {
            calls += 1;
            calls == 3
        }));
        assert_eq!(calls, 3);
    }

    #[test]
    fn k373_launchd() {
        let unit = render("launchd");
        for key in [
            "<key>Label</key><string>dev.komnet.daemon</string>",
            "<string>/opt/komnet</string>",
            "<key>KeepAlive</key>",
            "<key>SuccessfulExit</key><false/>",
        ] {
            assert!(unit.contains(key))
        }
    }
    #[test]
    fn k374_escaped_xml() {
        assert!(render("launchd").contains("a&amp;b&lt;c&gt;"))
    }
    #[test]
    fn k375_systemd() {
        let unit = render("systemd");
        assert!(unit.contains("WantedBy=default.target"));
        assert!(!unit.contains("User=root"));
        assert!(unit.contains("Restart=on-failure"))
    }
}
