//! A read-only npm registry for staged tarballs. Requests for missing first-
//! party packages always fail locally, even if an older version exists on npm.
use crate::{capture, run, version};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha512};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::Duration,
};
type Files = BTreeMap<String, Vec<u8>>;

fn integrity(bytes: &[u8]) -> Result<String> {
    let mut child = Command::new("base64")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&Sha512::digest(bytes))?;
    let out = child.wait_with_output()?;
    ensure!(out.status.success(), "base64 failed");
    Ok(format!(
        "sha512-{}",
        String::from_utf8(out.stdout)?.lines().collect::<String>()
    ))
}
fn package(bytes: &[u8]) -> Result<V> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(bytes));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path()?.as_ref() == Path::new("package/package.json") {
            let mut manifest = Vec::new();
            entry.read_to_end(&mut manifest)?;
            return Ok(serde_json::from_slice(&manifest)?);
        }
    }
    bail!("missing package/package.json")
}
fn stage(path: &Path, version: &str, origin: &str) -> Result<Files> {
    let mut files = Files::new();
    for file in fs::read_dir(path)? {
        let file = file?;
        let filename = file.file_name().to_string_lossy().to_string();
        if !filename.ends_with(".tgz") {
            continue;
        }
        let bytes = fs::read(file.path())?;
        let mut doc = package(&bytes)?;
        let name = doc["name"].as_str().context("missing npm name")?.to_owned();
        ensure!(
            name == "komnet" || name.starts_with("@komnet/"),
            "unknown tarball {name}"
        );
        ensure!(
            doc["version"] == version,
            "stale {name} in {}",
            path.display()
        );
        let url = format!("/{name}/-/{filename}");
        doc["dist"] = json!({"tarball":format!("{origin}{url}"),"integrity":integrity(&bytes)?});
        let metadata = json!({"name":name,"dist-tags":{"latest":version},"versions":{version:doc}});
        ensure!(
            files
                .insert(format!("/{name}"), serde_json::to_vec(&metadata)?)
                .is_none(),
            "duplicate npm package {name}"
        );
        files.insert(url, bytes);
    }
    for key in [
        "komnet",
        "@komnet/protocol",
        "@komnet/core",
        "@komnet/daemon",
        "@komnet/mcp",
    ] {
        ensure!(files.contains_key(&format!("/{key}")), "missing {key}");
    }
    Ok(files)
}
fn respond(mut stream: TcpStream, files: &Files) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut input = BufReader::new(&stream);
    let mut line = String::new();
    input.read_line(&mut line)?;
    let mut header = String::new();
    loop {
        header.clear();
        if input.read_line(&mut header)? == 0 || header == "\r\n" {
            break;
        }
    }
    let mut fields = line.split_whitespace();
    let method = fields.next().unwrap_or("");
    let raw = fields.next().unwrap_or("");
    let path = raw
        .split('?')
        .next()
        .unwrap_or("")
        .replace("%2f", "/")
        .replace("%2F", "/");
    let (status, mime, body, redirect) = if !matches!(method, "GET" | "HEAD") {
        (
            "405 Method Not Allowed",
            "text/plain",
            &[][..],
            String::new(),
        )
    } else if let Some(data) = files.get(&path) {
        let mime = if path.ends_with(".tgz") {
            "application/octet-stream"
        } else {
            "application/json"
        };
        ("200 OK", mime, &data[..], String::new())
    } else if path.starts_with("/@komnet/")
        || path == "/komnet"
        || path.starts_with("/komnet/")
        || !path.starts_with('/')
        || path.contains("..")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._@".contains(&b))
    {
        (
            "404 Not Found",
            "application/json",
            b"{}" as &[u8],
            String::new(),
        )
    } else {
        // Third-party SDK dependencies are read anonymously, never proxied
        // with a developer's registry credentials.
        (
            "302 Found",
            "text/plain",
            &[][..],
            format!("Location: https://registry.npmjs.org{raw}\r\n"),
        )
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\n{redirect}Content-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if method == "GET" {
        stream.write_all(body)?;
    }
    Ok(())
}

struct Consumer {
    dir: tempfile::TempDir,
    registry: String,
}
impl Consumer {
    fn new(path: &Path, version: &str) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let registry = format!("http://{}", listener.local_addr()?);
        let files = Arc::new(stage(path, version, &registry)?);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let files = files.clone();
                thread::spawn(move || {
                    let _ = respond(stream, &files);
                });
            }
        });
        let dir = tempfile::Builder::new().prefix("npm-").tempdir_in("/tmp")?;
        for path in ["user", "local", "npx", "global", "no-optional"] {
            fs::create_dir(dir.path().join(path))?;
        }
        Ok(Self { dir, registry })
    }
    fn command(&self, program: &str, work: &str) -> Command {
        let root = self.dir.path();
        let mut command = Command::new(program);
        command
            .current_dir(root.join(work))
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap())
            .env("HOME", root.join("user"))
            .env("USER", "fixture")
            .env("NO_COLOR", "1")
            .env("TMPDIR", root)
            .env("KOMNET_HOME", root.join("home"))
            .env("CODEX_HOME", root.join("codex"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "test@komnet.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "test@komnet.invalid")
            // Bare npx prefers an existing global command over the registry.
            // Keep this prefix empty and separate from the global-install test.
            .env("npm_config_prefix", root.join("user/npm-prefix"))
            .env("npm_config_globalconfig", root.join("empty-global.conf"))
            .env("npm_config_registry", &self.registry)
            .env("npm_config_replace_registry_host", "never")
            .env("npm_config_cache", root.join("cache"))
            .env("npm_config_ignore_scripts", "true")
            .env("npm_config_audit", "false")
            .env("npm_config_fund", "false")
            .env("npm_config_fetch_retries", "2")
            .env("npm_config_update_notifier", "false")
            .env("npm_config_userconfig", root.join("empty.conf"))
            .stdin(Stdio::null());
        command
    }
    fn consumers(&self, version: &str) -> Result<()> {
        let mut declarations = String::new();
        for lib in ["protocol", "core", "daemon", "mcp", "cli"] {
            let package = if lib == "cli" {
                "komnet".to_owned()
            } else {
                format!("@komnet/{lib}")
            };
            let schema: V =
                serde_json::from_slice(&fs::read(format!("crates/node/exports/{lib}.json"))?)?;
            let expected = schema["constants"]
                .as_object()
                .context("missing public constants")?
                .keys()
                .map(String::as_str)
                .chain(
                    schema["symbols"]
                        .as_array()
                        .context("missing public symbols")?
                        .iter()
                        .filter_map(V::as_str),
                )
                .collect::<std::collections::BTreeSet<_>>();
            let check = format!(
                r#"import assert from "node:assert/strict";
import * as actual from "{package}";
assert.deepEqual(Object.keys(actual).sort(), {});
if ("VERSION" in actual) assert.equal(actual.VERSION,"{version}");
if ("MCP_SERVER_VERSION" in actual) assert.equal(actual.MCP_SERVER_VERSION,"{version}");"#,
                serde_json::to_string(&expected)?
            );
            run(self
                .command("node", "local")
                .args(["--input-type=module", "-e", &check]))?;
            let consumer = fs::read_to_string(format!("crates/node/interop/{lib}.test.inc"))?;
            run(self
                .command("node", "local")
                .args(["--input-type=module", "-e", &consumer]))?;
            let mut names = schema["values"].as_array().unwrap().clone();
            names.extend(schema["types"].as_array().unwrap().iter().cloned());
            for group in schema["references"].as_object().unwrap().values() {
                names.extend(group.as_array().unwrap().iter().cloned());
            }
            for n in names {
                let name = n.as_str().context("invalid declaration name")?;
                declarations.push_str(&format!(
                    "import {{ {name} as {lib}_{name} }} from '{package}';\n"
                ));
            }
            println!("{package} consumers passed");
        }
        for suite in ["git", "rules"] {
            let code = fs::read_to_string(format!("crates/node/interop/{suite}.test.inc"))?;
            run(self
                .command("node", "local")
                .args(["--input-type=module", "-e", &code]))?;
        }
        declarations
            .push_str("// @ts-expect-error: numeric IDs are invalid\nprotocol_ulidTime(1);\n");
        fs::write(self.dir.path().join("local/consumer.mts"), declarations)?;
        run(self.command("./node_modules/.bin/tsc", "local").args([
            "--noEmit",
            "--strict",
            "--target",
            "es2023",
            "--module",
            "nodenext",
            "consumer.mts",
        ]))?;
        Ok(())
    }
    fn install(&self, version: &str) -> Result<()> {
        let cli = format!("komnet@{version}");
        let prefix = self.dir.path().join("global");
        let binary = prefix.join("bin/komnet");
        run(self
            .command("npm", "npx")
            .args(["install", "--global", "--include=optional", "--prefix"])
            .arg(&prefix)
            .arg(&cli))?;
        ensure!(
            capture(
                self.command(binary.to_str().unwrap(), "global")
                    .arg("--version")
            )?
            .trim()
                == version,
            "global install drift"
        );
        ensure!(
            capture(
                self.command("npx", "npx")
                    .args(["--yes", &cli, "--version"])
            )?
            .trim()
                == version,
            "npx install drift"
        );
        run(self.command("npm", "local").args([
            "install",
            "--include=optional",
            &cli,
            &format!("@komnet/mcp@{version}"),
            &format!("@komnet/daemon@{version}"),
            "typescript@5.9.3",
            "@types/node@24",
        ]))?;
        let bin = "./node_modules/.bin/komnet";
        ensure!(
            capture(self.command(bin, "local").arg("--version"))?.trim() == version,
            "local install drift"
        );
        let usage = self.command(bin, "local").arg("invalid-command").output()?;
        ensure!(
            usage.status.code() == Some(2),
            "CLI did not propagate usage exit"
        );
        run(self.command("git", "local").args([
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            "../remote.git",
        ]))?;
        run(self
            .command(bin, "local")
            .args(["init", "--agent", "consumer", "--network", "team", "--repo"])
            .arg(self.dir.path().join("remote.git")))?;
        self.probe(version)?;
        run(self
            .command("npm", "no-optional")
            .args(["install", "--omit=optional", &cli]))?;
        let missing = self.command(bin, "no-optional").arg("--version").output()?;
        ensure!(
            !missing.status.success()
                && String::from_utf8_lossy(&missing.stderr).contains("--include=optional"),
            "missing platform installed silently"
        );
        self.consumers(version)
    }
    fn probe(&self, version: &str) -> Result<()> {
        let mut child = self
            .command("./node_modules/.bin/komnetd", "local")
            .arg("--notify")
            .arg("none")
            .spawn()?;
        let socket = self.dir.path().join("home/daemon.sock");
        let result = (|| -> Result<()> {
            for _ in 0..150 {
                if socket.exists() {
                    break;
                }
                ensure!(child.try_wait()?.is_none(), "daemon shim exited early");
                thread::sleep(Duration::from_millis(100));
            }
            ensure!(socket.exists(), "daemon shim did not start");
            for mut cmd in [self.command("./node_modules/.bin/komnet-mcp", "local"), {
                let mut cmd = self.command("npx", "npx");
                cmd.args(["--yes", "komnet", "mcp"]);
                cmd
            }] {
                let program = cmd.get_program().to_string_lossy().into_owned();
                let mut mcp = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
                writeln!(
                    mcp.stdin.take().unwrap(),
                    "{}",
                    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"probe","version":"1"}}})
                )?;
                let out = mcp.wait_with_output()?;
                let reply: V = serde_json::from_slice(&out.stdout)?;
                ensure!(
                    out.status.success() && reply["result"]["serverInfo"]["version"] == version,
                    "MCP version mismatch from {program}, expected {version}, got {}",
                    reply["result"]["serverInfo"]["version"]
                );
            }
            // The shim must exec directly so SIGTERM reaches the daemon.
            run(self
                .command("kill", "local")
                .args(["-TERM", &child.id().to_string()]))?;
            for _ in 0..150 {
                if let Some(status) = child.try_wait()? {
                    ensure!(
                        status.success() && !socket.exists(),
                        "daemon termination cleanup"
                    );
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(100));
            }
            bail!("daemon did not respond to SIGTERM")
        })();
        if child.try_wait()?.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

pub fn verify(path: &str) -> Result<()> {
    let version = version::verify(None)?;
    Consumer::new(Path::new(path), &version)?.install(&version)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_does_not_forward_missing_komnet_or_writes() -> Result<()> {
        let files = Files::from([("/@komnet/core".into(), b"hello".to_vec())]);
        for (request, status) in [
            ("GET /@komnet%2fcore", "200"),
            ("GET /@komnet%2fmissing", "404"),
            ("GET /komnet", "404"),
            ("PUT /komnet", "405"),
            ("GET /zod", "302"),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0))?;
            let mut stream = TcpStream::connect(listener.local_addr()?)?;
            write!(stream, "{request} HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
            respond(listener.accept()?.0, &files)?;
            let mut text = String::new();
            stream.read_to_string(&mut text)?;
            assert!(text.starts_with(&format!("HTTP/1.1 {status}")), "{text}");
        }
        Ok(())
    }
}
