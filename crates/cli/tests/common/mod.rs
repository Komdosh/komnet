//! Real binary tests. All process state, Git transports and homes are private to the test.
#![allow(dead_code)] // Integration test executables exercise different parts of this fixture.
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;
pub const BIN: &str = env!("CARGO_BIN_EXE_komnet");

pub struct Test {
    pub root: TempDir,
    pub remote: PathBuf,
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
pub fn checked(output: Output, code: i32) -> String {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout={} stderr={}",
        text(&output.stdout),
        text(&output.stderr)
    );
    text(&output.stdout)
}
pub fn parse(data: &str) -> Value {
    serde_json::from_str(data).unwrap_or_else(|e| panic!("invalid JSON {e}: {data}"))
}
impl Test {
    pub fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix(if cfg!(windows) { "kn тест " } else { "kn-" })
            .tempdir_in(if cfg!(windows) {
                env::temp_dir()
            } else {
                PathBuf::from("/tmp")
            })
            .unwrap();
        let remote = root.path().join("transport.git");
        let context = Self { root, remote };
        context.bare(&context.remote);
        context
    }
    pub fn pair() -> Self {
        let t = Self::new();
        t.init("alice");
        t.run("alice", &["room", "create", "general"]);
        t.init("bob");
        t.run("bob", &["room", "join", "general"]);
        t
    }
    pub fn bare(&self, path: &Path) {
        checked(
            self.process("git")
                .args(["init", "--bare", "--quiet", "--initial-branch=main"])
                .arg(path)
                .output()
                .unwrap(),
            0,
        );
    }
    pub fn home(&self, agent: &str) -> PathBuf {
        let path = self.root.path().join(agent);
        #[cfg(windows)]
        let path = path.components().collect();
        path
    }
    pub fn init(&self, agent: &str) {
        self.run(
            agent,
            &[
                "init",
                "--repo",
                self.remote.to_str().unwrap(),
                "--network",
                "team",
                "--agent",
                agent,
            ],
        );
    }
    pub fn process(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        let home = self.home("user");
        fs::create_dir_all(&home).unwrap();
        c.current_dir(self.root.path())
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap())
            .env("HOME", &home)
            .env("CODEX_HOME", home.join(".codex"))
            .env("USER", "test")
            .env("NO_COLOR", "1")
            .env("TMPDIR", self.root.path())
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "komnet test")
            .env("GIT_COMMITTER_NAME", "komnet test")
            .env("GIT_AUTHOR_EMAIL", "test@komnet.invalid")
            .env("GIT_COMMITTER_EMAIL", "test@komnet.invalid")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        #[cfg(windows)]
        {
            c.env("SystemRoot", env::var_os("SystemRoot").unwrap())
                .env("USERPROFILE", &home)
                .env("TEMP", self.root.path())
                .env("TMP", self.root.path())
                .env("APPDATA", home.join("AppData/Roaming"));
        }
        c
    }
    pub fn command(&self, agent: &str) -> Command {
        let mut c = self.process(BIN);
        c.env("KOMNET_HOME", self.home(agent));
        c
    }
    pub fn run(&self, agent: &str, args: &[&str]) -> String {
        checked(self.command(agent).args(args).output().unwrap(), 0)
    }
    pub fn err(&self, agent: &str, args: &[&str], code: i32) -> String {
        let output = self.command(agent).args(args).output().unwrap();
        let e = text(&output.stderr);
        checked(output, code);
        e
    }
    pub fn json(&self, agent: &str, args: &[&str]) -> Value {
        parse(&checked(
            self.command(agent)
                .args(args)
                .arg("--json")
                .output()
                .unwrap(),
            0,
        ))
    }
    pub fn git(&self, path: &Path, args: &[&str]) -> String {
        checked(
            self.process("git")
                .current_dir(path)
                .args(args)
                .output()
                .unwrap(),
            0,
        )
    }
}
use std::{
    process::Child,
    thread::sleep,
    time::{Duration, Instant},
};
pub fn eventually(mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for fixture state"
        );
        sleep(Duration::from_millis(75));
    }
}

pub struct Running {
    pub child: Child,
    pub home: PathBuf,
}
impl Running {
    pub fn start(t: &Test) -> Self {
        Self::spawn(t, "none", None)
    }
    pub fn spawn(t: &Test, mode: &str, git: Option<&Path>) -> Self {
        let mut cmd = t.command("bob");
        if let Some(script) = git {
            cmd.env("KOMNET_GIT", script);
        }
        let child = cmd
            .args(["daemon", "run", "--notify", mode])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut daemon = Self {
            child,
            home: t.home("bob"),
        };
        eventually(|| {
            if let Some(status) = daemon.child.try_wait().unwrap() {
                let mut err = String::new();
                std::io::Read::read_to_string(&mut daemon.child.stderr.take().unwrap(), &mut err)
                    .unwrap();
                panic!("daemon exited during startup {status}: {err}")
            }
            komnet_daemon::Client::connect(&daemon.home)
                .and_then(|mut c| c.ping())
                .is_ok()
        });
        daemon
    }
    pub fn client(&self) -> komnet_daemon::Client {
        komnet_daemon::Client::connect(&self.home).unwrap()
    }
    pub fn shutdown(&mut self) {
        let result = self
            .client()
            .request(komnet_daemon::Method::Shutdown, serde_json::json!({}), None)
            .unwrap();
        assert_eq!(result["stopping"], true);
        eventually(|| self.child.try_wait().unwrap().is_some());
        assert!(self.child.wait().unwrap().success());
        assert!(!self.home.join("daemon.sock").exists())
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_some() {
            return;
        }
        if let Ok(mut c) = komnet_daemon::Client::connect(&self.home) {
            let _ = c.request(komnet_daemon::Method::Shutdown, serde_json::json!({}), None);
        }
        let start = Instant::now();
        while self.child.try_wait().ok().flatten().is_none() {
            if start.elapsed() >= Duration::from_secs(10) {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            sleep(Duration::from_millis(50))
        }
    }
}
