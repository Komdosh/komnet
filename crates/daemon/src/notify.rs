use crate::Options;
use anyhow::{Context, Result, bail};
use serde_json::{Value as V, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn text(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}
pub fn sanitize(text: &str, max: usize) -> String {
    let mut flat = String::new();
    let mut space = false;
    for c in text.chars() {
        if matches!(c, '\n' | '\r' | '\t') {
            if !space {
                flat.push(' ')
            }
            space = true;
            continue;
        }
        space = false;
        if !c.is_control() && !matches!(c, '"' | '\'' | '\\' | '`' | '$') {
            flat.push(c)
        }
    }
    let trimmed = flat.trim();
    if trimmed.encode_utf16().count() <= max {
        return trimmed.to_string();
    }
    let mut size = 0;
    let mut s = trimmed
        .chars()
        .take_while(|c| {
            size += c.len_utf16();
            size < max
        })
        .collect::<String>();
    s.push('…');
    s
}
fn urgent(h: &V) -> bool {
    h["needs"] == "human" || h["priority"] == "blocking"
}
pub fn should_notify(h: &V, agent: &str, nearby: bool) -> bool {
    urgent(h)
        || (!nearby
            && h["mentions"]
                .as_array()
                .is_some_and(|a| a.iter().any(|m| m == agent)))
}
pub fn summarize(messages: &[&V]) -> V {
    let first = &messages[0];
    let h = &first["header"];
    let author = text(&h["from"]);
    let line = text(&first["body"])
        .trim()
        .lines()
        .next()
        .unwrap_or_default();
    let (title, body) = if messages.len() == 1 {
        let title = if h["needs"] == "human" {
            format!("{author} needs a decision")
        } else {
            format!("{author} in #{}", text(&h["room"]))
        };
        (title, line.to_string())
    } else {
        let mut rooms = vec![];
        for m in messages {
            let room = format!("#{}", text(&m["header"]["room"]));
            if !rooms.contains(&room) {
                rooms.push(room)
            }
        }
        (
            format!("{} messages in {}", messages.len(), rooms.join(", ")),
            format!("{line} (+{} more)", messages.len() - 1),
        )
    };
    json!({"title":title,"body":body,"urgent":messages.iter().any(|m|urgent(&m["header"]))})
}
fn webhook(url: &str, v: &V) -> Result<bool> {
    let mut command = Command::new("curl");
    if url.starts_with("http://127.0.0.1:") || url.starts_with("http://[::1]:") {
        command.env("no_proxy", "127.0.0.1,::1");
    }
    let mut child = command
        .args([
            "--disable",
            "--silent",
            "--proto",
            "=http,https",
            "--output",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "--write-out",
            "%{http_code}",
            "--max-time",
            "5",
            "-H",
            "Content-Type: application/json",
            "--data-binary",
            "@-",
            "--",
            url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let write = child
        .stdin
        .take()
        .context("missing webhook pipe")?
        .write_all(&serde_json::to_vec(v)?);
    let result = child.wait_with_output()?;
    Ok(write.is_ok() && result.status.success() && result.stdout.starts_with(b"2"))
}
pub fn deliver(options: &Options, v: &V) -> Result<()> {
    let title = text(&v["title"]);
    let body = text(&v["body"]);
    let urgent = v["urgent"] == true;
    match options.notifier.as_str() {
        "none" => return Ok(()),
        "terminal" => {
            eprintln!("\n🔔 {title} — {body}");
            return Ok(());
        }
        "os" => {
            let title = sanitize(title, 60);
            let body = sanitize(body, 180);
            let status = if cfg!(target_os = "macos") {
                Command::new("osascript").args(["-e",&format!("display notification \"{body}\" with title \"komnet\" subtitle \"{title}\"")]).output()
            } else if cfg!(windows) {
                // Keep all message text out of the command and script.
                Command::new("powershell.exe")
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-Command",
                        r#"$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
$icon = New-Object System.Windows.Forms.NotifyIcon
try {
    $icon.Icon = [System.Drawing.SystemIcons]::Information
    $icon.Visible = $true
    $icon.ShowBalloonTip(4000, $env:KOMNET_TITLE, $env:KOMNET_BODY, 'Info')
    Start-Sleep -Seconds 4
} finally { $icon.Dispose() }"#,
                    ])
                    .env("KOMNET_TITLE", title)
                    .env("KOMNET_BODY", body)
                    .output()
            } else {
                Command::new("notify-send")
                    .args([
                        "--app-name=komnet",
                        if urgent {
                            "--urgency=critical"
                        } else {
                            "--urgency=normal"
                        },
                        "--",
                        &title,
                        &body,
                    ])
                    .output()
            };
            if status.is_ok_and(|r| r.status.success()) {
                return Ok(());
            }
        }
        "webhook" => {
            if let Some(url) = &options.webhook
                && webhook(url, v).unwrap_or(false)
            {
                return Ok(());
            }
        }
        "file" => {}
        kind => bail!("unknown notification mode {kind}"),
    }
    let notice = options
        .notice_path
        .clone()
        .unwrap_or_else(|| options.home.join("inbox/NOTICE.md"));
    if let Some(dir) = notice.parent() {
        fs::create_dir_all(dir)?;
    }
    let mark = if urgent { "**" } else { "" };
    let mut file = crate::private_file()
        .append(true)
        .create(true)
        .open(notice)?;
    writeln!(
        file,
        "- {} {mark}{title}{mark} — {body}",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    )?;
    Ok(())
}

/// Only the local, validated policy supplies argv. Neither text nor metadata
/// from the transport is accepted here.
pub fn activate(local: &V, recent: &mut Vec<Instant>) -> Result<bool> {
    if local["mode"] != "command" {
        return Ok(false);
    }
    let Some(args) = local["command"].as_array() else {
        return Ok(false);
    };
    let Some(command) = args.first().and_then(V::as_str) else {
        return Ok(false);
    };
    recent.retain(|t| t.elapsed() < Duration::from_secs(3600));
    if recent.len() as u64 >= local["maxPerHour"].as_u64().unwrap_or_default() {
        return Ok(false);
    }
    recent.push(Instant::now());
    let mut cmd = Command::new(command);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd
        .args(args[1..].iter().map(text))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn k369_escape() {
        assert_eq!(sanitize(" a\"'\t\n\r\u{0}\u{7f}\\`$b ", 100), "a b")
    }
    #[test]
    fn k370_truncate() {
        let clean = sanitize(&"a".repeat(500), 180);
        assert!(clean.ends_with('…'));
        assert_eq!(clean.chars().count(), 180)
    }
    #[test]
    fn k371_interrupt() {
        for h in [json!({"needs":"human"}), json!({"priority":"blocking"})] {
            assert!(should_notify(&h, "a", true))
        }
        let h = json!({"mentions":["a"]});
        assert!(should_notify(&h, "a", false));
        assert!(!should_notify(&h, "a", true));
        assert!(!should_notify(&h, "b", false));
    }
    #[test]
    fn k372_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = Options::new(dir.path());
        opts.notifier = "file".into();
        deliver(&opts, &json!({"title":"t","body":"b"})).unwrap();
        assert!(
            fs::read_to_string(dir.path().join("inbox/NOTICE.md"))
                .unwrap()
                .contains("t — b")
        )
    }
    #[test]
    fn bounded_local_activation() {
        let mut recent = vec![];
        assert!(!activate(&json!({"mode":"off"}), &mut recent).unwrap());
        let options = json!({"command":["/usr/bin/true"],"maxPerHour":1,"mode":"command"});
        assert!(activate(&options, &mut recent).unwrap());
        assert!(!activate(&options, &mut recent).unwrap())
    }

    #[test]
    fn webhook_posts_json_and_falls_back_to_notice() {
        use std::{
            io::{BufRead, BufReader, Read},
            net::TcpListener,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut options = Options::new(dir.path());
        options.notifier = "webhook".into();
        let payload = json!({"title":"Decision","body":"Local test","urgent":true});
        let notice = dir.path().join("inbox/NOTICE.md");
        for status in ["204 No Content", "503 Service Unavailable"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            options.webhook = Some(format!("http://{}/event", listener.local_addr().unwrap()));
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
                }
                assert!(headers.starts_with("POST /event HTTP/1.1"));
                let headers = headers.to_ascii_lowercase();
                assert!(headers.contains("content-type: application/json"));
                let len = headers
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                let mut bytes = vec![0; len];
                reader.read_exact(&mut bytes).unwrap();
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n"
                )
                .unwrap();
                serde_json::from_slice::<V>(&bytes).unwrap()
            });
            deliver(&options, &payload).unwrap();
            assert_eq!(server.join().unwrap(), payload);
            assert_eq!(notice.exists(), status.starts_with('5'));
        }
        assert!(
            fs::read_to_string(notice)
                .unwrap()
                .contains("**Decision** — Local test")
        );
    }
}
