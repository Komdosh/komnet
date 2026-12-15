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
    let mut fd = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: fd borrows one open descriptor through a single bounded poll.
    ensure!(
        unsafe { libc::poll(&mut fd, 1, 30000) } == 1,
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

fn mcp(client: &Client, mode: &str) -> Result<()> {
    let mut fixture = Reference::load();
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
        if output.buffer().is_empty() {
            readable(output.get_ref())?;
        }
        let mut line = String::new();
        ensure!(
            output.read_line(&mut line)? > 0,
            "MCP exited before {method}"
        );
        let msg: V =
            serde_json::from_str(&line).with_context(|| format!("invalid MCP stdout: {line}"))?;
        ensure!(
            msg["id"] == id && msg["jsonrpc"] == "2.0" && msg.get("error").is_none(),
            "bad MCP response: {msg}"
        );
        match id {
            5 => ensure!(
                msg["result"]["tools"]
                    .as_array()
                    .is_some_and(|tools| tools.len() == 18),
                "unexpected tool registry"
            ),
            6 => ensure!(
                msg["result"]["isError"] != true
                    && msg["result"]["content"][0]["text"]
                        .as_str()
                        .is_some_and(|s| s.contains("safety")),
                "rooms failed: {msg}"
            ),
            _ => fixture.check(method, &msg)?,
        }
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

pub(super) fn exchange(server: &Client, client: &Client) -> Result<()> {
    mcp(client, "direct")?;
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
            mcp(client, "daemon")?;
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
