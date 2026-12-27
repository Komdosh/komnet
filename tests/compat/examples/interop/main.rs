//! Run with the untouched v2 native archive and a separately built candidate.
//! Both inputs are mandatory so a missing download cannot weaken the matrix.
use anyhow::{Context, Result, bail, ensure};
use komnet_compat::Reference;
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
mod recovery;
mod streams;

fn file_sha256(path: &Path) -> Result<String> {
    let mut reader = BufReader::new(fs::File::open(path)?);
    let mut sha = Sha256::new();
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        sha.update(chunk);
        let len = chunk.len();
        reader.consume(len);
    }
    Ok(hex::encode(sha.finalize()))
}

fn baseline(file: &Path, dir: &Path) -> Result<PathBuf> {
    let versions: V = serde_json::from_str(include_str!("../../reference.json"))?;
    let os = match env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        other => bail!("unsupported OS {other}"),
    };
    let arch = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => bail!("unsupported CPU {other}"),
    };
    let name = format!("komnet-v2.0.0-{os}-{arch}.tar.gz");
    ensure!(
        versions["sha256"][&name] == file_sha256(file)?,
        "reference hash differs from pinned {name}"
    );
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(file)?));
    let mut entries = tar.entries()?;
    let mut item = entries.next().context("empty reference archive")??;
    ensure!(
        item.path()?.as_ref() == Path::new("komnet") && item.header().entry_type().is_file(),
        "unexpected v2 archive"
    );
    let bin = dir.join("komnet");
    item.unpack(&bin)?;
    ensure!(entries.next().is_none(), "unexpected v2 payload");
    Ok(bin)
}

fn executable(path: &Path, body: &str) -> Result<()> {
    fs::write(path, body)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[derive(Clone)]
struct Client {
    root: PathBuf,
    bin: PathBuf,
    home: PathBuf,
}

impl Client {
    fn connect(root: &Path, bin: &Path, name: &str) -> Result<Self> {
        let home = root.join(name);
        fs::create_dir(&home)?;
        let machine = format!("{name}-desk");
        fs::write(
            home.join("machine.json"),
            json!({"v":1,"machine":{"id":machine,"label":machine}}).to_string(),
        )?;
        let client = Self {
            root: root.into(),
            bin: bin.into(),
            home,
        };
        client.checked(&[
            "init",
            "--network",
            "acme",
            "--repo",
            root.join("remote.git").to_str().unwrap(),
            "--agent",
            name,
        ])?;
        Ok(client)
    }
    fn switch(&self, bin: &Path) -> Self {
        Self {
            bin: bin.into(),
            ..self.clone()
        }
    }
    fn dir(&self) -> PathBuf {
        self.home.join("networks/acme")
    }
    fn command(&self) -> Command {
        let mut cmd = process(&self.root, &self.bin);
        cmd.env("KOMNET_HOME", &self.home);
        cmd
    }
    fn version(&self) -> Result<String> {
        Ok(self.checked(&["--version"])?.trim().to_owned())
    }
    fn checked(&self, args: &[&str]) -> Result<String> {
        let mut cmd = self.command();
        cmd.args(["--direct", "--json"]).args(args);
        let output = invoke(&mut cmd, 0)?;
        Ok(String::from_utf8(output.stdout)?)
    }
    fn fail(&self, args: &[&str], code: i32) -> Result<String> {
        let out = invoke(self.command().arg("--direct").args(args), code)?;
        Ok(String::from_utf8(out.stderr)?)
    }
    fn json(&self, args: &[&str]) -> Result<V> {
        let out = self.checked(args)?;
        serde_json::from_str(&out).with_context(|| format!("{args:?}: {out}"))
    }
    fn sync(&self) -> Result<()> {
        let report = self.json(&["sync"])?;
        for field in ["unverified", "unreadable", "anomalies"] {
            ensure!(report[field] == json!([]), "unexpected {field}: {report}");
        }
        Ok(())
    }
    fn git(&self, path: &Path, args: &[&str]) -> Result<String> {
        let out = invoke(
            process(&self.root, Path::new("git"))
                .current_dir(path)
                .args(args),
            0,
        )?;
        Ok(String::from_utf8(out.stdout)?)
    }
    fn remote(&self, args: &[&str]) -> Result<String> {
        self.git(&self.root.join("remote.git"), args)
    }
    fn show(&self, branch: &str, path: &str) -> Result<String> {
        self.remote(&["show", &format!("{branch}:{path}")])
    }
}

fn process(root: &Path, program: &Path) -> Command {
    let mut cmd = Command::new(program);
    let mut paths = vec![root.join("tools")];
    paths.extend(env::split_paths(&env::var_os("PATH").unwrap()));
    cmd.current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("CODEX_HOME", root.join(".codex"))
        .env("PATH", env::join_paths(paths).unwrap())
        .env("TMPDIR", root)
        .env("USER", "fixture")
        .env("NO_COLOR", "1")
        .env("TZ", "UTC")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "test@komnet.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@komnet.invalid")
        .env("GIT_AUTHOR_DATE", "2026-03-04T05:06:07Z")
        .env("GIT_COMMITTER_DATE", "2026-03-04T05:06:07Z")
        .stdin(Stdio::null());
    cmd
}
fn invoke(cmd: &mut Command, code: i32) -> Result<Output> {
    let out = cmd.output()?;
    ensure!(
        out.status.code() == Some(code),
        "{} {:?} returned {}, expected {code}\nstdout: {}\nstderr: {}",
        cmd.get_program().to_string_lossy(),
        cmd.get_args().collect::<Vec<_>>(),
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out)
}

struct Pair {
    a: Client,
    b: Client,
    _root: TempDir,
}
impl Pair {
    fn new(left: &Path, right: &Path) -> Result<Self> {
        // macOS socket paths are limited to 104 bytes.
        let root = tempfile::Builder::new().prefix("kn-").tempdir_in("/tmp")?;
        let path = root.path();
        fs::create_dir(path.join("tools"))?;
        for name in ["notify-send", "osascript"] {
            executable(&path.join("tools").join(name), "#!/bin/sh\nexit 0\n")?;
        }
        invoke(
            process(path, Path::new("git")).args([
                "init",
                "--bare",
                "--quiet",
                "--initial-branch=main",
                "remote.git",
            ]),
            0,
        )?;
        let data = Reference::load();
        let a = Client::connect(path, left, "alice")?;
        data.check("create", &json!(a.checked(&["room", "create", "safety"])?))?;
        let b = Client::connect(path, right, "bob")?;
        data.check("join", &json!(b.checked(&["room", "join", "safety"])?))?;
        Ok(Self { a, b, _root: root })
    }
}

fn field<'a>(v: &'a V, name: &str) -> Result<&'a str> {
    v[name]
        .as_str()
        .with_context(|| format!("missing {name}: {v}"))
}
fn check_send(
    fixture: &Reference,
    name: &str,
    actual: &V,
    candidate: bool,
    recipient: &str,
) -> Result<()> {
    if !candidate {
        return fixture.check(name, actual);
    }
    let id = field(actual, "id")?;
    let mut legacy = actual.clone();
    let fields = legacy.as_object_mut().context("missing send result")?;
    let evidence = json!({
        "publication": fields.remove("publication"),
        "forecast": fields.remove("forecast"),
        "trace": fields.remove("trace"),
    });
    let expected = json!({
        "publication": "pushed",
        "forecast": [{"agent":recipient,"outlook":"reaches","reason":"follows #safety"}],
        "trace": format!("komnet trace {id}"),
    });
    ensure!(
        evidence == expected,
        "candidate mismatch for {name}\nexpected {expected}\nobserved {evidence}"
    );
    fixture.check(name, &legacy)
}

fn direct(a: &Client, b: &Client, candidate: &Path) -> Result<()> {
    let mut fixture = Reference::load();
    let head = a.remote(&["rev-parse", "room/safety"])?;
    let q = a.json(&["ask", "safety", "What question?", "--mention", "bob"])?;
    let id = field(&q, "id")?;
    ensure!(id.len() == 26 && q["thread"] == id, "bad question ID");
    fixture.bind("$question", &q["id"])?;
    fixture.bind("$sent", &q["ts"])?;
    fixture.bind("$seen", &json!(head.trim()))?;
    check_send(&fixture, "ask", &q, a.bin == candidate, "bob")?;
    b.sync()?;
    let inbox = b.json(&["inbox"])?;
    let item = &inbox["items"][0];
    ensure!(
        inbox["items"].as_array().is_some_and(|x| x.len() == 1),
        "expected one delivery: {inbox}"
    );
    let path = field(item, "path")?;
    ensure!(
        path.starts_with("rooms/safety/msg/")
            && path.ends_with(&format!("-alice-{}.md", &id[16..])),
        "invalid message path: {path}"
    );
    fixture.bind("$path", &item["path"])?;
    fixture.check("item", item)?;
    let markdown = fs::read_to_string(b.home.join(format!("inbox/bob/safety--{id}.md")))?;
    fixture.check("markdown", &json!(markdown))?;
    fixture.check("message", &json!(b.show("room/safety", path)?))?;
    let reply = b.json(&["answer", id, "Done"])?;
    ensure!(reply["id"] != q["id"], "question ID reused");
    fixture.bind("$reply", &reply["id"])?;
    fixture.bind("$answered", &reply["ts"])?;
    check_send(&fixture, "answer", &reply, b.bin == candidate, "alice")?;
    let receipts = b.json(&["receipts", "safety"])?;
    fixture.bind("$viewed", &receipts[0]["updatedAt"])?;
    fixture.check("receipt", &receipts[0])?;
    let receipt: V = serde_json::from_str(&b.show("main", "rooms/safety/receipts/bob.json")?)?;
    ensure!(
        receipt["read_ids"] == json!([id]),
        "missing exact view: {receipt}"
    );
    ensure!(
        b.json(&["inbox"])?["items"] == json!([]),
        "reply did not complete parent"
    );
    let processed = b.json(&["inbox", "--processed"])?;
    ensure!(
        processed["items"][0]["id"] == id && processed["items"][0]["processedAt"].is_string(),
        "missing completion {processed}"
    );
    a.sync()?;
    fixture.check("trace", &a.json(&["trace", id])?)?;
    let tip = a.remote(&["rev-parse", "room/safety"])?;
    a.remote(&["merge-base", "--is-ancestor", head.trim(), tip.trim()])?;
    let files = a.remote(&[
        "ls-tree",
        "-r",
        "--name-only",
        "room/safety",
        "--",
        "rooms/safety/msg/",
    ])?;
    ensure!(files.lines().count() == 2, "expected two messages: {files}");
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let archive = PathBuf::from(
        args.next()
            .context("pass the pinned v2 archive and the candidate binary")?,
    );
    let source = fs::canonicalize(args.next().context("missing candidate binary")?)?;
    let scratch = tempfile::tempdir()?;
    // Holding one copy also protects long matrix runs from a concurrent rebuild.
    let candidate = scratch.path().join("candidate");
    fs::copy(&source, &candidate)?;
    println!("Candidate SHA-256 {}", file_sha256(&candidate)?);
    let filter = args.next().map(|arg| arg.to_string_lossy().to_string());
    ensure!(args.next().is_none(), "unexpected arguments");
    let old = baseline(&archive, scratch.path())?;
    let mut selected = 0;
    for (name, left, right) in [
        ("old-old", &old, &old),
        ("old-rust", &old, &candidate),
        ("rust-old", &candidate, &old),
        ("rust-rust", &candidate, &candidate),
    ] {
        if filter.as_ref().is_some_and(|f| f != name) {
            continue;
        }
        selected += 1;
        println!("Starting {name}");
        let Pair { a, b, _root } = Pair::new(left, right)?;
        direct(&a, &b, &candidate).with_context(|| format!("direct {name}"))?;
        println!("{name} CLI, disk, Git and exact receipts passed");
        let human = a.json(&[
            "ask",
            "safety",
            "Confirm fixture",
            "--needs",
            "human",
            "--mention",
            "bob",
        ])?;
        b.sync()?;
        let id = field(&human, "id")?;
        ensure!(
            b.fail(&["answer", id, "No"], 1)?.contains("human"),
            "unguarded ordinary answer"
        );
        streams::relay(&b, id)?;
        let rows = a.json(&["read", "safety"])?;
        ensure!(
            rows.as_array()
                .unwrap()
                .iter()
                .any(|m| m["authorKind"] == "human" && m["inReplyTo"] == id),
            "missing attributed relay"
        );
        streams::exchange(&a, &a.switch(right), right == &candidate)?;
        println!("{name} IPC, MCP and pseudo-terminal passed");
        recovery::race(&a, &b)?;
        println!("{name} concurrent pushes passed");
        recovery::resume(left, right)?;
        println!("{name} interrupted seal recovery passed");
    }
    if filter.as_deref().is_none_or(|f| f == "signed") {
        selected += 1;
        legacy_signed_delivery(&old, &candidate)?;
        println!("Rust verified a signed message from the published client");
    }
    if filter.as_deref().is_none_or(|f| f == "locks") {
        selected += 1;
        let Pair { a, b, _root } = Pair::new(&old, &candidate)?;
        streams::shared_lock(&a, &candidate)?;
        streams::shared_lock(&b, &old)?;
        println!("Old and Rust clients respected each other's live writer locks");
    }
    if filter.as_deref().is_none_or(|f| f == "budget") {
        selected += 1;
        recovery::budget(&old, &candidate)?;
        recovery::budget(&candidate, &old)?;
        println!("Mixed reply budgets, active tasks and human reset passed");
    }
    if filter.as_deref().is_none_or(|f| f == "read-retry") {
        selected += 1;
        recovery::interrupted_read(&candidate)?;
        println!("Transient Git read recovered the pending message exactly once");
    }
    if filter.as_deref().is_none_or(|f| f == "nested") {
        selected += 1;
        recovery::nested_network(&old, &candidate)?;
        println!("Nested and sibling networks survived upgrade and rollback");
    }
    if filter.as_deref().is_none_or(|f| f == "upgrade") {
        selected += 1;
        recovery::upgrade(&old, &candidate)?;
        println!("Same-home upgrade and rollback passed");
    }
    if filter.as_deref().is_none_or(|f| f == "rejoin") {
        selected += 1;
        recovery::rejoin(&old, &candidate)?;
        println!("Completed work survived a room leave, rejoin and rollback");
    }
    if filter.as_deref().is_none_or(|f| f == "metrics") {
        selected += 1;
        for (name, bin) in [("old", &old), ("rust", &candidate)] {
            let Pair { a, b, _root } = Pair::new(bin, bin)?;
            let numbers = streams::measure(&a, &b)?;
            println!("Metrics {name}: {numbers}");
        }
        println!("v2 archive {} bytes", archive.metadata()?.len());
        for entry in source.parent().unwrap().read_dir()? {
            let file = entry?.path();
            if file.to_string_lossy().ends_with(".tar.gz") {
                println!("{} {} bytes", file.display(), file.metadata()?.len());
            }
        }
    }
    ensure!(selected > 0, "unknown matrix row");
    Ok(())
}

fn legacy_signed_delivery(old: &Path, candidate: &Path) -> Result<()> {
    let Pair { a, b, _root } = Pair::new(old, candidate)?;
    let net = a.dir().join("net");
    a.git(&net, &["pull", "--ff-only", "origin", "main"])?;
    let key = a.home.join("fixture-key");
    invoke(
        process(&a.root, Path::new("ssh-keygen"))
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "fixture", "-f"])
            .arg(&key),
        0,
    )?;
    a.git(
        &net,
        &[
            "config",
            "user.signingkey",
            key.to_str().context("missing key file")?,
        ],
    )?;
    let manifest = net.join(".komnet/net.yaml");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)?.replace("authenticity: git", "authenticity: signed"),
    )?;
    let public = fs::read_to_string(key.with_extension("pub"))?;
    fs::write(
        net.join(".komnet/allowed_signers"),
        format!("alice {public}"),
    )?;
    a.git(
        &net,
        &["add", "--", ".komnet/net.yaml", ".komnet/allowed_signers"],
    )?;
    a.git(&net, &["commit", "-m", "fixture: require signatures"])?;
    a.git(&net, &["push", "origin", "main"])?;
    let sent = a.json(&[
        "send",
        "safety",
        "Signed fixture\n\nTwo lines 🔎\n",
        "--mention",
        "bob",
    ])?;
    b.sync()?;
    let inbox = b.json(&["inbox"])?;
    let item = &inbox["items"][0];
    ensure!(
        item["id"] == sent["id"] && sent["id"].is_string(),
        "missing signed delivery"
    );
    let raw = a.show("room/safety", field(item, "path")?)?;
    ensure!(
        raw.contains("BEGIN SSH SIGNATURE"),
        "old client did not sign the message"
    );

    // A changed trust file must cause an authenticity warning. Without this
    // negative control, a receiver stuck in Git mode could also pass.
    a.git(&net, &["pull", "--ff-only", "origin", "main"])?;
    fs::write(
        net.join(".komnet/allowed_signers"),
        format!("different {public}"),
    )?;
    a.git(
        &net,
        &[
            "commit",
            "-m",
            "fixture: remove signer",
            "--",
            ".komnet/allowed_signers",
        ],
    )?;
    a.git(&net, &["push", "origin", "main"])?;
    let next = a.json(&["send", "safety", "Untrusted signer", "--mention", "bob"])?;
    let report = b.json(&["sync"])?;
    ensure!(
        report["unverified"][0]["id"] == next["id"] && next["id"].is_string(),
        "signature failure not detected: {report}"
    );
    Ok(())
}
