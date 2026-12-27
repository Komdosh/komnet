use super::*;
use std::os::fd::{AsRawFd, FromRawFd};

/// Always reap children when a comparison fails. Prevent stalled reads from
/// blocking the verifier if a candidate stops speaking the protocol.
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
impl Process {
    fn wait(&mut self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.0.try_wait()? {
                ensure!(status.success(), "process failed: {status}");
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "child did not exit");
            thread::sleep(Duration::from_millis(20));
        }
    }
}
fn readable(file: &impl AsRawFd) -> Result<()> {
    before(file, Instant::now() + Duration::from_secs(30))
}
fn before(file: &impl AsRawFd, deadline: Instant) -> Result<()> {
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as i32;
    ensure!(remaining > 0, "protocol response deadline exceeded");
    let mut fd = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd borrows one open descriptor through a single bounded poll.
    ensure!(
        unsafe { libc::poll(&mut fd, 1, remaining) } == 1,
        "no protocol data after 30 seconds"
    );
    Ok(())
}

pub(super) fn relay(client: &Client, id: &str) -> Result<()> {
    let (mut master, mut slave) = (-1, -1);
    // SAFETY: two separate outputs receive the allocated PTY descriptors.
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    ensure!(result == 0, "openpty: {}", std::io::Error::last_os_error());
    // SAFETY: each descriptor is valid and adopted exactly once.
    let (mut terminal, slave) =
        unsafe { (fs::File::from_raw_fd(master), fs::File::from_raw_fd(slave)) };
    for file in [&terminal, &slave] {
        // SAFETY: the files hold both descriptors until after spawning.
        ensure!(
            unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
            "fcntl failed"
        );
    }
    let mut child = Process(
        client
            .command()
            .args(["--direct", "answer", id, "Confirmed", "--as-human"])
            .stdin(slave.try_clone()?)
            .stdout(slave)
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    let mut output = String::new();
    while !output.contains("[y/N]") {
        readable(&terminal)?;
        let mut bytes = [0; 512];
        let count = terminal.read(&mut bytes)?;
        ensure!(
            count > 0 && output.len() < 8192,
            "missing terminal confirmation: {output}"
        );
        output.push_str(&String::from_utf8_lossy(&bytes[..count]));
    }
    ensure!(
        output.contains("Confirmed") && output.contains("safety"),
        "missing relay context: {output}"
    );
    terminal.write_all(b"yes\r")?;
    while !output.contains("recorded as a human-relayed decision") {
        readable(&terminal).with_context(|| format!("waiting for the relay result: {output}"))?;
        let mut bytes = [0; 512];
        let count = terminal.read(&mut bytes)?;
        ensure!(
            count > 0 && output.len() < 8192,
            "missing terminal result: {output}"
        );
        output.push_str(&String::from_utf8_lossy(&bytes[..count]));
    }
    child.wait().context("TTY relay")
}

fn mcp(client: &Client, mode: &str, candidate: bool) -> Result<()> {
    let mut fixture = if candidate {
        Reference::candidate_mcp()
    } else {
        Reference::load()
    };
    fixture.bind("$version", &json!(client.version()?))?;
    let mut cmd = client.command();
    if mode == "direct" {
        cmd.arg("--direct");
    }
    let mut child = Process(
        cmd.arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let mut input = child.0.stdin.take().unwrap();
    let mut output = BufReader::new(child.0.stdout.take().unwrap());
    for (id, method, params) in [
        (
            1,
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}),
        ),
        (2, "notifications/initialized", json!({})),
        (3, "resources/list", json!({})),
        (4, "resources/templates/list", json!({})),
        (5, "tools/list", json!({})),
        (
            6,
            "tools/call",
            json!({"name":"komnet_rooms","arguments":{}}),
        ),
    ] {
        let mut request = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 2 {
            request["id"] = json!(id);
        }
        writeln!(input, "{request}")?;
        input.flush()?;
        if id == 2 {
            continue;
        }
        let mut bytes = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if output.buffer().is_empty() {
                before(output.get_ref(), deadline)?;
            }
            let chunk = output.fill_buf()?;
            ensure!(!chunk.is_empty(), "MCP exited before {method}");
            let stop = chunk.iter().position(|b| *b == b'\n');
            let end = stop.map(|n| n + 1).unwrap_or(chunk.len());
            ensure!(
                bytes.len() + end < 2 * 1024 * 1024,
                "oversized MCP response"
            );
            bytes.extend_from_slice(&chunk[..end]);
            output.consume(end);
            if stop.is_some() {
                break;
            }
        }
        let mut msg: V = serde_json::from_slice(&bytes).context("invalid MCP stdout")?;
        ensure!(
            msg["id"] == id && msg["jsonrpc"] == "2.0" && msg.get("error").is_none(),
            "bad MCP response: {msg}"
        );
        if id == 6 {
            let text = &mut msg["result"]["content"][0]["text"];
            *text = serde_json::from_str(text.as_str().context("missing rooms text")?)?;
        }
        fixture.check(method, &msg)?;
    }
    drop(input);
    child.wait().context("MCP exit")?;
    ensure!(
        output.fill_buf()?.is_empty(),
        "unexpected MCP output after final response"
    );
    let mut log = String::new();
    child.0.stderr.take().unwrap().read_to_string(&mut log)?;
    ensure!(
        log.contains(&format!("komnet mcp: {mode} mode")),
        "wrong MCP backend: {log}"
    );
    Ok(())
}

pub(super) fn exchange(server: &Client, client: &Client, candidate: bool) -> Result<()> {
    mcp(client, "direct", candidate)?;
    let mut daemon = Process(
        server
            .command()
            .args(["daemon", "run"])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    let socket = server.home.join("daemon.sock");
    let start = Instant::now();
    let stream = loop {
        if let Ok(stream) = UnixStream::connect(&socket) {
            break stream;
        }
        ensure!(
            daemon.0.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(30),
            "daemon did not start"
        );
        thread::sleep(Duration::from_millis(50));
    };
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    ensure!(
        socket.metadata()?.permissions().mode() & 0o777 == 0o600,
        "socket mode"
    );
    let mut connection = BufReader::new(stream);
    let mut fixture = Reference::load();
    fixture.bind("$pid", &json!(daemon.0.id()))?;
    let config: V = serde_yaml::from_str(&server.show("main", "rooms/safety/room.yaml")?)?;
    fixture.bind("$created", &config["created"])?;
    for (id, method) in [(1, "ping"), (2, "roomShow"), (3, "shutdown")] {
        if id == 3 {
            let out = invoke(client.command().args(["status", "--json"]), 0)?;
            let status: V = serde_json::from_slice(&out.stdout)?;
            ensure!(
                status["mode"] == "daemon" && status["daemon"]["pid"] == daemon.0.id(),
                "socket fallback: {status}"
            );
            mcp(client, "daemon", candidate)?;
        }
        let line = format!(
            "{}\n",
            json!({"id":id,"network":"acme","method":method,"params":{"room":"safety"}})
        );
        for chunk in line.as_bytes().chunks(7) {
            connection.get_mut().write_all(chunk)?;
        }
        let mut response = String::new();
        connection.read_line(&mut response)?;
        fixture.check(method, &serde_json::from_str(&response)?)?;
    }
    drop(connection);
    daemon.wait().context("daemon exit")?;
    ensure!(!socket.exists(), "stale socket");
    Ok(())
}

/// Measure each implementation on a fresh two-home fixture. All polling is
/// passive after daemon startup. No status request forces an artificial wake.
pub(super) fn measure(a: &Client, b: &Client) -> Result<V> {
    let mut launch = vec![];
    for _ in 0..5 {
        let start = Instant::now();
        a.version()?;
        launch.push(start.elapsed().as_micros());
    }
    let mut delivery = vec![];
    for _ in 0..3 {
        let start = Instant::now();
        let m = a.json(&["send", "safety", "measurement", "--mention", "bob"])?;
        b.sync()?;
        let id = field(&m, "id")?;
        ensure!(
            b.home.join(format!("inbox/bob/safety--{id}.md")).is_file(),
            "notification not staged"
        );
        delivery.push(start.elapsed().as_millis());
    }
    let hook = b.root.join("git-counter");
    executable(
        &hook,
        r#"#!/bin/sh
case " $* " in
 *" fetch "*) echo fetch >> "$HOME/operations" ;;
 *" ls-remote "*) echo poll >> "$HOME/operations" ;;
 *" commit "*) echo commit >> "$HOME/operations" ;;
esac
exec git "$@"
"#,
    )?;
    let start = Instant::now();
    let m = a.json(&["send", "safety", "daemon measurement", "--mention", "bob"])?;
    let id = field(&m, "id")?;
    let mut daemon = Process(
        b.command()
            .env("KOMNET_GIT", &hook)
            .args(["daemon", "run"])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?,
    );
    while !b.home.join(format!("inbox/bob/safety--{id}.md")).is_file() {
        ensure!(
            daemon.0.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(60),
            "daemon did not stage incoming delivery"
        );
        thread::sleep(Duration::from_millis(20));
    }
    let initial = start.elapsed().as_millis();
    let ops = b.root.join("operations");
    let startup = fs::read_to_string(&ops)?;
    ensure!(
        startup.contains("poll") && startup.contains("fetch"),
        "missing Git counters"
    );
    let since = Instant::now();
    let mut idle = vec![];
    for _ in 0..4 {
        thread::sleep(Duration::from_secs(5));
        let out = invoke(
            process(&b.root, Path::new("ps")).args([
                "-p",
                &daemon.0.id().to_string(),
                "-o",
                "rss=,%cpu=",
            ]),
            0,
        )?;
        let line = String::from_utf8(out.stdout)?;
        let mut fields = line.split_whitespace();
        let rss: u64 = fields.next().context("missing RSS")?.parse()?;
        let cpu: f64 = fields.next().context("missing CPU sample")?.parse()?;
        idle.push(json!({"rssKiB":rss,"cpuPercent":cpu}));
    }
    let elapsed = since.elapsed().as_millis();
    let all = fs::read_to_string(ops)?;
    let quiet = all
        .strip_prefix(&startup)
        .context("operation log was truncated")?;
    ensure!(
        !quiet.contains("fetch") && !quiet.contains("commit"),
        "unnecessary quiet Git work: {quiet}"
    );
    let mut socket = UnixStream::connect(b.home.join("daemon.sock"))?;
    writeln!(
        socket,
        "{}",
        json!({"id":1,"method":"shutdown","params":{}})
    )?;
    daemon.wait()?;
    recovery::tighten(a)?;
    let start = Instant::now();
    let sealed = a.json(&["seal", "safety"])?;
    let seal_ms = start.elapsed().as_millis();
    ensure!(sealed["sealed"] == 3, "incorrect seal sample: {sealed}");
    Ok(
        json!({"bytes":a.bin.metadata()?.len(),"launchMicros":launch,"directDeliveryMs":delivery,
        "daemonStartupDeliveryMs":initial,"initialFetches":startup.matches("fetch").count(),
        "quietMs":elapsed,"quietSamples":idle,"polls":quiet.matches("poll").count(),
        "quietFetches":quiet.matches("fetch").count(),"sealMs":seal_ms}),
    )
}

/// Hold one writer inside git commit, then start the other implementation
/// against the very same home. Both must commit once, in that order.
pub(super) fn shared_lock(owner: &Client, other: &Path) -> Result<()> {
    let hook = owner.home.join("commit-barrier");
    executable(
        &hook,
        r#"#!/bin/sh
set -eu
case " $* " in
 *" commit "*)
    printf '%s\n' "$WRITER" >> "$KOMNET_HOME/commits"
    n=0
    while [ ! -f "$KOMNET_HOME/release" ]; do
        n=$((n+1))
        [ "$n" -lt 1000 ] || exit 1
        sleep 0.02
    done ;;
esac
exec git "$@"
"#,
    )?;
    let head = owner.remote(&["rev-parse", "room/safety"])?;
    let send = |client: &Client, name: &str| -> Result<Process> {
        Ok(Process(
            client
                .command()
                .env("KOMNET_GIT", &hook)
                .env("WRITER", name)
                .args(["--direct", "--json", "send", "safety", name])
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()?,
        ))
    };
    let mut first = send(owner, "first")?;
    let commits = owner.home.join("commits");
    let start = Instant::now();
    while !commits.exists() {
        ensure!(
            first.0.try_wait()?.is_none() && start.elapsed() < Duration::from_secs(30),
            "first writer never committed"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let lock = owner.dir().join("lock");
    let holder = fs::read(&lock)?;
    ensure!(
        serde_json::from_slice::<V>(&holder)?["pid"] == first.0.id(),
        "unexpected lock owner"
    );
    let mut second = send(&owner.switch(other), "second")?;
    thread::sleep(Duration::from_millis(900));
    ensure!(
        second.0.try_wait()?.is_none()
            && fs::read(&lock)? == holder
            && fs::read_to_string(&commits)? == "first\n",
        "second writer bypassed a live lock"
    );
    fs::write(owner.home.join("release"), b"go")?;
    first.wait()?;
    second.wait()?;
    for mut child in [first, second] {
        let reply: V = serde_json::from_reader(child.0.stdout.take().unwrap())?;
        ensure!(reply["delivery"] == "pushed", "send was not published");
    }
    ensure!(
        !lock.exists() && fs::read_to_string(commits)? == "first\nsecond\n",
        "incorrect writer ordering"
    );
    let count = owner.remote(&[
        "rev-list",
        "--count",
        &format!("{}..room/safety", head.trim()),
    ])?;
    ensure!(count.trim() == "2", "expected two commits, found {count}");
    Ok(())
}
