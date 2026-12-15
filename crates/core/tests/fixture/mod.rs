//! Exercise the real network API from fresh, independent homes. Each test
//! re-enters its exact selector under an isolated process environment, so Git
//! never uses a developer's identity, hooks, transports or signing setup.
use komnet_core::dispatch;
use serde_json::{Value as V, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const ROOM: &str = "work";
pub const PROJECT: &str = "acme";
pub const A: &str = "author";
pub const B: &str = "peer";

pub fn isolated(run: impl FnOnce(&Path)) {
    let thread = std::thread::current();
    let name = thread.name().unwrap();
    if env::var("KOMNET_ISOLATED_NETWORK_TEST").as_deref() == Ok(name) {
        let dir = tempfile::tempdir_in(env::temp_dir()).unwrap();
        let remote = dir.path().join("remote.git");
        let init = Command::new("git")
            .args(["init", "--bare", "--quiet", "--initial-branch=main"])
            .arg(&remote)
            .status()
            .unwrap();
        assert!(init.success());
        run(dir.path());
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let child = Command::new(env::current_exe().unwrap())
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap())
        .env("HOME", home.path())
        .env("USER", "fixture")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("TMPDIR", home.path())
        .env("KOMNET_ISOLATED_NETWORK_TEST", name)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "test@komnet.invalid")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "test@komnet.invalid")
        .args(["--exact", name, "--nocapture"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && out.contains("1 passed"),
        "{}{}",
        out,
        String::from_utf8_lossy(&child.stderr)
    );
}

pub struct Agent(pub PathBuf);
impl Agent {
    pub fn connect(dir: &Path, id: &str, machine: &str) -> Self {
        let home = dir.join(id);
        fs::create_dir(&home).unwrap();
        fs::write(
            home.join("machine.json"),
            json!({"id":machine,"label":machine}).to_string(),
        )
        .unwrap();
        let agent = Self(home);
        agent.call("init", json!({"agent":id,"remote":dir.join("remote.git")}));
        if id == A {
            agent.call("roomCreate", json!({"replyBudget":6}));
        } else {
            agent.call("roomJoin", json!({}));
        }
        agent
    }
    pub fn request(&self, method: &str, mut params: V) -> anyhow::Result<V> {
        if params.get("room").is_none() {
            params["room"] = json!(ROOM);
        }
        dispatch(&self.0, Some(PROJECT), method, &params)
    }
    pub fn call(&self, method: &str, params: V) -> V {
        self.request(method, params)
            .unwrap_or_else(|e| panic!("{method} failed: {e:#}"))
    }
    pub fn sync(&self) {
        let r = self.call("sync", json!({}));
        assert_eq!(r["unreadable"], json!([]));
    }
}

pub fn pair(dir: &Path) -> (Agent, Agent) {
    let author = Agent::connect(dir, A, "desk");
    let peer = Agent::connect(dir, B, "other");
    author.sync();
    peer.sync();
    (author, peer)
}
