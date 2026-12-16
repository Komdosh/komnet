#![cfg(unix)] // Uses executable shell fixtures and Unix permissions.
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

struct Install {
    dir: TempDir,
    bin: PathBuf,
    destination: PathBuf,
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

impl Install {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let bin = dir.path().join("tools");
        let destination = dir.path().join("bin with space");
        fs::create_dir(&bin).unwrap();
        fs::create_dir(&destination).unwrap();
        script(
            &bin.join("uname"),
            r#"if [ "$1" = -s ]; then echo "${OS:-Linux}"; else echo "${CPU:-amd64}"; fi"#,
        );
        script(
            &bin.join("git"),
            r#"if [ "$1" = --version ]; then echo "git version ${GIT_TEST_VERSION:-2.42.0}"; exit; fi
echo "$*" >> "$HOME/git.log"
case "$*" in
  *https*) exit 1 ;;
  *git@github.com*) for dest do :; done; mkdir "$dest" ;;
  *describe*) exit 0 ;;
  *) exit 2 ;;
esac"#,
        );
        script(&bin.join("gh"), r#"echo v2.1.0"#);
        script(
            &bin.join("curl"),
            r#"case "$2" in
  */releases/latest) echo '{"tag_name": "v2.1.0"}';;
  *) cp "$HOME/${2##*/}" "$4";;
esac"#,
        );
        script(
            &bin.join("cargo"),
            r#"echo "$*" > "$HOME/cargo.log"
[ "$1" = build ] && [ "$2" = --locked ] && [ "$3" = --release ] && [ "$4" = --target-dir ] || exit 1
mkdir -p "$5/release"
cp "$HOME/komnet" "$5/release/komnet""#,
        );
        script(&destination.join("komnet"), "echo previous");
        fs::write(dir.path().join("library"), "untouched").unwrap();
        Self {
            dir,
            bin,
            destination,
        }
    }
    fn archive(&self, version: &str, target: &str, body: &str) {
        let dir = self.dir.path();
        script(&dir.join("komnet"), body);
        let name = format!("komnet-v{version}-{target}.tar.gz");
        assert!(
            Command::new("tar")
                .args(["-czf", &name, "komnet"])
                .env("COPYFILE_DISABLE", "1")
                .current_dir(dir)
                .status()
                .unwrap()
                .success()
        );
        let hash = hex::encode(Sha256::digest(fs::read(dir.join(&name)).unwrap()));
        fs::write(dir.join("SHA256SUMS"), format!("{hash}  {name}\n")).unwrap();
    }

    fn command(&self) -> Command {
        let mut c = Command::new("/bin/sh");
        c.env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("HOME", self.dir.path())
            .env("KOMNET_LIB_DIR", self.dir.path().join("library"))
            .env("KOMNET_INSTALL_DIR", &self.destination)
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../install.sh"));
        c
    }
    fn installed(&self) -> String {
        fs::read_to_string(self.destination.join("komnet")).unwrap()
    }
    fn success(&self, out: Output) {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            fs::read_to_string(self.dir.path().join("library")).unwrap(),
            "untouched"
        );
    }
}

#[test]
fn installer_latest_pinned_aliases_and_downgrade() {
    let i = Install::new();
    i.archive("2.1.0", "linux-x64", "echo 2.1.0");
    i.success(i.command().output().unwrap());
    assert!(i.installed().contains("2.1.0"));
    assert!(
        fs::read_to_string(i.destination.join("komnet.previous"))
            .unwrap()
            .contains("previous")
    );
    fs::remove_file(i.bin.join("gh")).unwrap();
    i.success(i.command().output().unwrap());
    assert!(
        fs::read_to_string(i.destination.join("komnet.previous"))
            .unwrap()
            .contains("previous")
    );
    for (os, cpu, target) in [
        ("Darwin", "arm64", "darwin-arm64"),
        ("Darwin", "x86_64", "darwin-x64"),
        ("Linux", "aarch64", "linux-arm64"),
    ] {
        i.archive("2.0.0", target, "echo 2.0.0");
        i.success(
            i.command()
                .env("OS", os)
                .env("CPU", cpu)
                .env("KOMNET_VERSION", "v9.9.9")
                .args(["--version", "2.0.0"])
                .output()
                .unwrap(),
        );
        assert!(i.installed().contains("2.0.0"));
        assert!(
            fs::read_to_string(i.destination.join("komnet.previous"))
                .unwrap()
                .contains("2.1.0")
        );
    }
}

#[test]
fn installer_integrity_guard_preserves_previous_command() {
    let i = Install::new();
    let dir = i.dir.path();
    let old = i.installed();
    assert!(!i.command().output().unwrap().status.success());
    i.archive("2.1.0", "linux-x64", "echo 2.1.0");
    let sums = dir.join("SHA256SUMS");
    let contents = fs::read_to_string(&sums).unwrap();
    for bad in [
        "".into(),
        contents.replace("2.1.0", "2x1x0"),
        contents.repeat(2),
        "a  komnet-v2.1.0-linux-x64.tar.gz\n".to_string(),
    ] {
        fs::write(&sums, bad).unwrap();
        assert!(!i.command().output().unwrap().status.success());
        assert_eq!(old, i.installed());
    }
    i.archive("2.1.0", "linux-x64", "echo 2.1.0");
    fs::write(dir.join("komnet-v2.1.0-linux-x64.tar.gz"), "garbage").unwrap();
    let out = i.command().output().unwrap();
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("CHECKSUM MISMATCH")
    );
    for body in ["exit 42", "echo 2.0.9", "echo ''"] {
        i.archive("2.1.0", "linux-x64", body);
        assert!(!i.command().output().unwrap().status.success());
        assert_eq!(old, i.installed());
    }
    assert!(!i.destination.join("komnet.previous").exists());
}

#[test]
fn installer_refuses_bad_platform_git_or_tag() {
    let i = Install::new();
    for (key, value, reason) in [
        ("CPU", "riscv64", "unsupported architecture"),
        ("OS", "MINGW64", "install.ps1"),
        ("GIT_TEST_VERSION", "2.41.0", "git 2.42+"),
        ("KOMNET_VERSION", "../../bad", "invalid release"),
    ] {
        let out = i.command().env(key, value).output().unwrap();
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains(reason));
    }
    fs::remove_file(i.bin.join("git")).unwrap();
    let out = i.command().env("PATH", &i.bin).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("git 2.42+"));
}

#[test]
fn installer_builds_selected_source_after_https_failure() {
    let i = Install::new();
    i.archive("2.1.0", "linux-x64", "echo 2.1.0");
    let install = i.dir.path().join("custom");
    i.success(
        i.command()
            .env("KOMNET_VERSION", "v2.1.0")
            .args(["--from-source", "--install-dir"])
            .arg(&install)
            .output()
            .unwrap(),
    );
    let git = fs::read_to_string(i.dir.path().join("git.log")).unwrap();
    assert!(git.contains("--branch v2.1.0 https://github.com/Komdosh/komnet.git"));
    assert!(git.contains("--branch v2.1.0 git@github.com:Komdosh/komnet.git"));
    assert!(git.contains("describe --tags --exact-match --match v2.1.0"));
    let cargo = fs::read_to_string(i.dir.path().join("cargo.log")).unwrap();
    assert!(
        cargo.contains("build --locked --release") && cargo.contains("-p komnet-cli --bin komnet")
    );
    assert!(
        fs::read_to_string(install.join("komnet"))
            .unwrap()
            .contains("2.1.0")
    );
    i.success(i.command().env("KOMNET_FROM_SOURCE", "1").output().unwrap());
    assert!(
        fs::read_to_string(i.dir.path().join("git.log"))
            .unwrap()
            .contains("--branch main")
    );
}
