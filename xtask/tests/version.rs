use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

fn cmd(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("version")
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir)
        .output()
        .unwrap()
}

fn run(dir: &Path, args: &[&str]) -> String {
    let output = cmd(dir, args);
    assert!(
        output.status.success(),
        "xtask {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn k101_committed_version_agreement() {
    assert!(run(root(), &["--verify"]).contains("version sites agree"));
}

#[test]
fn k102_verify_refuses_mismatch() {
    let result = cmd(root(), &["--verify", "9.9.9"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("version drift"));
}

#[test]
fn k103_decision_json() {
    let dir = fixture();
    let d: Value = serde_json::from_str(&run(dir.path(), &["--check"])).unwrap();
    for field in ["current", "next"] {
        semver::Version::parse(d[field].as_str().unwrap()).unwrap();
    }
    for field in ["releasable", "requiresManual"] {
        assert!(d[field].is_boolean());
    }
    assert!(matches!(
        d["level"].as_str(),
        Some("none" | "feature" | "patch" | "breaking")
    ));
    assert!(matches!(
        d["auto"].as_str(),
        Some("none" | "manual" | "patch")
    ));
    assert!(!d["reason"].as_str().unwrap().is_empty());
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Release rehearsal")
        .env("GIT_COMMITTER_NAME", "Release rehearsal")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn commit(dir: &Path, subject: &str) {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-qm", subject]);
}

fn fixture() -> TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "--initial-branch=main"]);
    fs::write(dir.join("Cargo.toml"),"[workspace]\nmembers = [\"members/*\"]\nresolver=\"3\"\n[workspace.package]\nversion = \"2.0.0\"\n").unwrap();
    for name in [
        "komnet-compat",
        "komnet-node",
        "komnet-protocol",
        "komnet-core",
        "komnet-daemon",
        "komnet-mcp",
        "komnet-cli",
        "xtask",
    ] {
        let path = dir.join("members").join(name);
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(
            path.join("Cargo.toml"),
            format!("[package]\nname=\"{name}\"\nversion.workspace = true\nedition=\"2024\"\n"),
        )
        .unwrap();
        fs::write(path.join("src/lib.rs"), "").unwrap();
    }
    assert!(
        Command::new("cargo")
            .args(["generate-lockfile", "--offline"])
            .current_dir(dir)
            .status()
            .unwrap()
            .success()
    );
    for name in ["protocol", "core", "daemon", "mcp", "cli"] {
        let path = dir.join("packages").join(name);
        fs::create_dir_all(&path).unwrap();
        let data = json!({"name":if name=="cli" {"komnet"} else {name},"version":"2.0.0","mcpName":"io.github.Komdosh/komnet"});
        fs::write(path.join("package.json"), data.to_string()).unwrap();
    }
    for plugin in ["codex", "codex-gateway"] {
        let path = dir.join("plugins").join(plugin).join(".codex-plugin");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("plugin.json"), r#"{"version":"2.0.0"}"#).unwrap();
    }
    let mut server: Value =
        serde_json::from_str(&fs::read_to_string(root().join("server.json")).unwrap()).unwrap();
    server["version"] = json!("2.0.0");
    server["packages"][0]["version"] = json!("2.0.0");
    fs::write(dir.join("server.json"), server.to_string()).unwrap();
    fs::write(dir.join("CHANGELOG.md"),"## [Unreleased]\n\nRust migration and downgrade guidance.\n\n## [2.0.0] — 2026-01-01\n\nPast notes.\n\n[Unreleased]: https://example.invalid/repo/compare/v2.0.0...HEAD\n[2.0.0]: https://example.invalid/repo/releases/tag/v2.0.0\n").unwrap();
    commit(dir, "chore(release): 2.0.0");
    git(dir, &["tag", "-a", "v2.0.0", "-m", "fixture"]);
    tmp
}

#[test]
fn release_cycle_and_negative_controls() {
    let tmp = fixture();
    let dir = tmp.path();
    let check = || serde_json::from_str::<Value>(&run(dir, &["--check"])).unwrap();
    let apply = |version: &str| {
        run(dir, &["--apply", version, "--date", "2026-12-15"]);
    };
    fs::write(dir.join("notes"), "Port the project").unwrap();
    commit(dir, "feat: native client");
    for invalid in ["2.0.0", "2.0.1", "1.9.0", "2.1.0-beta.1", "bad"] {
        assert!(!cmd(dir, &["--apply", invalid]).status.success());
    }
    git(dir, &["switch", "-c", "candidate"]);
    assert!(!cmd(dir, &["--apply", "2.1.0"]).status.success());
    git(dir, &["switch", "main"]);
    apply("2.1.0");
    assert_eq!(
        run(dir, &["--notes"]),
        "Rust migration and downgrade guidance."
    );
    assert!(run(dir, &["--verify", "2.1.0"]).contains("agree"));
    assert_eq!(
        fs::read_to_string(dir.join("Cargo.lock"))
            .unwrap()
            .matches("version = \"2.1.0\"")
            .count(),
        8
    );
    assert!(
        Command::new("cargo")
            .args(["metadata", "--format-version=1", "--locked", "--offline"])
            .current_dir(dir)
            .output()
            .unwrap()
            .status
            .success()
    );
    let log = fs::read(dir.join("CHANGELOG.md")).unwrap();
    apply("2.1.0");
    assert_eq!(log, fs::read(dir.join("CHANGELOG.md")).unwrap());
    commit(dir, "chore(release): 2.1.0");
    git(dir, &["tag", "-a", "v2.1.0", "-m", "first"]);
    assert!(!cmd(dir, &["--apply", "2.1.0"]).status.success());
    fs::write(
        dir.join("members/komnet-core/src/lib.rs"),
        "pub fn encode(n:u32)->String{format!(\"{n:04}\")}\n",
    )
    .unwrap();
    commit(dir, "fix: pad sequence numbers");
    let d = check();
    assert_eq!(d["auto"], "patch");
    assert_eq!(d["next"], "2.1.1");
    assert!(d["releasable"].as_bool().unwrap());
    apply(d["next"].as_str().unwrap());
    assert!(run(dir, &["--notes"]).contains("fix: pad sequence numbers"));
    assert!(
        fs::read_to_string(dir.join("CHANGELOG.md"))
            .unwrap()
            .contains("/compare/v2.1.0...v2.1.1")
    );
    commit(dir, "chore(release): 2.1.1");
    git(dir, &["tag", "-a", "v2.1.1", "-m", "patch"]);
    fs::write(dir.join("notes"), "More docs").unwrap();
    commit(dir, "docs: clarification");
    assert_eq!(check()["auto"], "none");
    fs::write(dir.join("notes"), "Changed public API").unwrap();
    commit(dir, "feat!: change a contract");
    assert_eq!(check()["auto"], "manual");
    assert_eq!(check()["releasable"], false);
    apply("2.2.0");
    assert!(run(dir, &["--verify", "2.2.0"]).contains("agree"));
}

#[test]
fn rejects_drift_at_each_site_before_writing() {
    let tmp = fixture();
    let dir = tmp.path();
    for path in [
        "packages/protocol/package.json",
        "packages/core/package.json",
        "packages/daemon/package.json",
        "packages/mcp/package.json",
        "packages/cli/package.json",
        "plugins/codex/.codex-plugin/plugin.json",
        "plugins/codex-gateway/.codex-plugin/plugin.json",
        "server.json",
        "Cargo.lock",
        "Cargo.toml",
    ] {
        let site = dir.join(path);
        let text = fs::read_to_string(&site).unwrap();
        for (i, _) in text.match_indices("2.0.0") {
            let mut mutated = text.clone();
            mutated.replace_range(i..i + 5, "9.9.9");
            fs::write(&site, mutated).unwrap();
            assert!(!cmd(dir, &["--verify"]).status.success(), "{path}");
            assert!(!cmd(dir, &["--apply", "2.1.0"]).status.success(), "{path}");
        }
        fs::write(&site, text).unwrap();
    }
    git(dir, &["diff", "--exit-code"]);
}

#[test]
fn isolated_release_routes_and_partial_recovery() {
    let source = fixture();
    let scratch = tempfile::tempdir().unwrap();
    let src = root().join("xtask/tests/fixtures/rehearsal.sh");
    let output = Command::new("bash")
        .arg(src)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", scratch.path())
        .env("TMPDIR", scratch.path())
        .env("RUNNER_TEMP", scratch.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .env("EXEC", env!("CARGO_BIN_EXE_xtask"))
        .env("FIXTURE", source.path())
        .env("SCRIPTS", root().join("packaging/release"))
        .env("CARGO_REAL", env!("CARGO"))
        .current_dir(source.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
