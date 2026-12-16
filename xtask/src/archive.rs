use crate::{capture, git, run, version};
use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const TARGETS: &[(&str, &str)] = &[
    ("darwin-arm64", "aarch64-apple-darwin"),
    ("darwin-x64", "x86_64-apple-darwin"),
    ("linux-arm64", "aarch64-unknown-linux-gnu"),
    ("linux-x64", "x86_64-unknown-linux-gnu"),
    ("windows-arm64", "aarch64-pc-windows-msvc"),
    ("windows-x64", "x86_64-pc-windows-msvc"),
];

pub fn native() -> Result<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("macos", "aarch64") => Ok("darwin-arm64"),
        ("macos", "x86_64") => Ok("darwin-x64"),
        ("linux", "aarch64") => Ok("linux-arm64"),
        ("linux", "x86_64") => Ok("linux-x64"),
        ("windows", "aarch64") => Ok("windows-arm64"),
        ("windows", "x86_64") => Ok("windows-x64"),
        (os, arch) => bail!("unsupported target {os}/{arch}"),
    }
}

pub fn target_dir() -> Result<PathBuf> {
    let metadata: serde_json::Value =
        serde_json::from_str(&capture(Command::new("cargo").args([
            "metadata",
            "--format-version=1",
            "--locked",
            "--no-deps",
        ]))?)?;
    Ok(PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .context("missing target directory")?,
    ))
}

pub fn executable(suffix: &str) -> &'static str {
    if suffix.starts_with("windows-") {
        "komnet.exe"
    } else {
        "komnet"
    }
}

pub fn build_binary() -> Result<PathBuf> {
    let mut cargo = Command::new("cargo");
    cargo.args([
        "build",
        "--locked",
        "--release",
        "-p",
        "komnet-cli",
        "--bin",
        "komnet",
    ]);
    let dir = target_dir()?;
    // Link the MSVC runtime into the standalone executable. Specifying the
    // target explicitly keeps host proc macros on the normal dynamic runtime.
    #[cfg(all(windows, target_env = "msvc"))]
    let dir = {
        let host = TARGETS
            .iter()
            .find(|t| Some(t.0) == native().ok())
            .context("unknown Windows host")?
            .1;
        cargo
            .args(["--target", host])
            .env("RUSTFLAGS", "-C target-feature=+crt-static");
        dir.join(host)
    };
    run(&mut cargo)?;
    let path = dir.join("release").join(executable(native()?));
    check_cpu(native()?, &fs::read(&path)?)?;
    #[cfg(target_os = "macos")]
    {
        run(Command::new("codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(&path))?;
        run(Command::new("codesign")
            .args(["--verify", "--strict"])
            .arg(&path))?;
    }
    let libs = if cfg!(windows) {
        // Windows package smoke tests run with an empty PATH. Check the PE
        // import directory with the native toolchain in Windows CI.
        String::new()
    } else if cfg!(target_os = "macos") {
        capture(Command::new("otool").arg("-L").arg(&path))?
    } else {
        capture(Command::new("ldd").arg(&path))?
    };
    println!("{libs}");
    for line in libs.lines().filter(|l| !l.ends_with(':')) {
        for dependency in [
            "libnode",
            "libsqlite",
            "libstd-",
            "/opt/homebrew/",
            "/usr/local/",
            "not found",
        ] {
            ensure!(
                !line.contains(dependency),
                "unexpected dynamic dependency: {line}"
            );
        }
    }
    smoke(&path, &version::current()?)?;
    fs::create_dir_all("dist-bin")?;
    fs::copy(&path, Path::new("dist-bin").join(executable(native()?)))?;
    Ok(path)
}

pub fn smoke(path: &Path, version: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut cmd = Command::new(path.canonicalize()?);
    cmd.current_dir(dir.path())
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", dir.path())
        .arg("--version");
    let actual = capture(&mut cmd)?;
    ensure!(
        actual.trim() == version,
        "executable version mismatch: expected {version}, got {actual}"
    );
    let help = capture(
        Command::new(path.canonicalize()?)
            .current_dir(dir.path())
            .env_clear()
            .env("HOME", dir.path())
            .env("PATH", dir.path())
            .arg("--help"),
    )?;
    ensure!(
        help.contains("komnet") && help.contains("inbox"),
        "missing usage text"
    );
    Ok(())
}

pub fn check_cpu(target: &str, bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() >= 64, "truncated native image");
    let arm = target.ends_with("-arm64");
    let valid = if target.starts_with("windows-") {
        let offset = u32::from_le_bytes(bytes[60..64].try_into()?) as usize;
        let pe = bytes.get(offset..).context("invalid PE offset")?;
        bytes.starts_with(b"MZ")
            && pe.len() >= 26
            && pe.starts_with(b"PE\0\0")
            && u16::from_le_bytes([pe[4], pe[5]]) == (if arm { 0xaa64 } else { 0x8664 })
            && pe[24..26] == [0x0b, 0x02]
    } else if target.starts_with("linux-") {
        bytes.starts_with(b"\x7fELF\x02\x01")
            && u16::from_le_bytes([bytes[18], bytes[19]]) == if arm { 183 } else { 62 }
    } else {
        bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
            && u32::from_le_bytes(bytes[4..8].try_into()?)
                == if arm { 0x0100000c } else { 0x01000007 }
    };
    ensure!(valid, "unexpected executable architecture for {target}");
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    sha: String,
    run: String,
    toolchain: String,
    target: String,
    file: String,
    digest: String,
    size: usize,
}

fn run_id() -> String {
    env::var("GITHUB_RUN_ID").unwrap_or_else(|_| "local".to_owned())
}

fn archive_name(version: &str, suffix: &str) -> String {
    format!("komnet-v{version}-{suffix}.tar.gz")
}

fn pack(suffix: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    let gzip = GzEncoder::new(Vec::new(), Compression::best());
    let mut tar = tar::Builder::new(gzip);
    let mut header = tar::Header::new_ustar();
    header.set_mode(0o755);
    header.set_size(bytes.len() as u64);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    tar.append_data(&mut header, executable(suffix), bytes)?;
    Ok(tar.into_inner()?.finish()?)
}

fn unpack(suffix: &str, archive: &[u8]) -> Result<Vec<u8>> {
    let mut tar = tar::Archive::new(GzDecoder::new(archive));
    let mut entries = tar.entries()?;
    let mut file = entries.next().context("empty tarball")??;
    ensure!(
        file.path()?.as_ref() == Path::new(executable(suffix))
            && file.header().entry_type().is_file()
            && file.header().mode()? == 0o755,
        "expected executable komnet at tar root"
    );
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    ensure!(entries.next().is_none(), "unexpected additional file");
    Ok(bytes)
}

fn manifest(
    archive: &[u8],
    version: &str,
    suffix: &str,
    target: &str,
    sha: &str,
    toolchain: &str,
) -> Manifest {
    Manifest {
        version: version.to_owned(),
        sha: sha.to_owned(),
        run: run_id(),
        toolchain: toolchain.to_owned(),
        target: target.to_owned(),
        file: archive_name(version, suffix),
        digest: hex::encode(Sha256::digest(archive)),
        size: archive.len(),
    }
}

fn toolchain() -> Result<String> {
    let compiler = capture(Command::new("rustc").arg("--version"))?;
    let pin = fs::read_to_string("rust-toolchain.toml")?.parse::<toml_edit::DocumentMut>()?;
    let channel = pin["toolchain"]["channel"]
        .as_str()
        .context("unversioned Rust compiler")?;
    ensure!(
        compiler.split_whitespace().nth(1) == Some(channel),
        "rustc does not match rust-toolchain.toml"
    );
    Ok(compiler.trim().to_owned())
}

pub fn package(expected: Option<&str>) -> Result<()> {
    let version = version::verify(None)?;
    let suffix = native()?;
    if let Some(expected) = expected {
        ensure!(
            expected == suffix,
            "wrong runner for {expected}: got {suffix}"
        );
    }
    let target = TARGETS
        .iter()
        .find(|t| t.0 == suffix)
        .context("unknown suffix")?
        .1;
    let triple = capture(Command::new("rustc").arg("-vV"))?;
    ensure!(
        triple
            .lines()
            .any(|s| s.strip_prefix("host: ") == Some(target)),
        "expected rustc host {target}"
    );
    let path = build_binary()?;
    let archive = pack(suffix, &fs::read(&path)?)?;
    let sha = git(&["rev-parse", "HEAD"])?;
    let m = manifest(&archive, &version, suffix, target, &sha, &toolchain()?);
    let dir = Path::new("dist-bin");
    fs::write(dir.join(&m.file), &archive)?;
    fs::write(
        dir.join(format!("{suffix}.json")),
        serde_json::to_string_pretty(&m)?,
    )?;
    let tmp = tempfile::tempdir()?;
    let installed = tmp.path().join(executable(suffix));
    fs::write(&installed, unpack(suffix, &archive)?)?;
    #[cfg(unix)]
    fs::set_permissions(&installed, fs::Permissions::from_mode(0o755))?;
    smoke(&installed, &version)?;
    println!("{}  {}", m.digest, m.file);
    Ok(())
}

fn validate(dir: &Path, version: &str, sha: &str, toolchain: &str, run: &str) -> Result<String> {
    let mut sums = String::new();
    for &(suffix, target) in TARGETS {
        let path = dir.join(format!("{suffix}.json"));
        let m: Manifest = serde_json::from_slice(
            &fs::read(&path).with_context(|| format!("missing manifest for {suffix}"))?,
        )?;
        ensure!(
            m.version == version
                && m.sha == sha
                && m.toolchain == toolchain
                && m.run == run
                && m.target == target
                && m.file == archive_name(version, suffix),
            "manifest drift for {suffix}"
        );
        let bytes = fs::read(dir.join(&m.file))?;
        ensure!(
            bytes.len() == m.size && hex::encode(Sha256::digest(&bytes)) == m.digest,
            "checksum mismatch for {}",
            m.file
        );
        check_cpu(suffix, &unpack(suffix, &bytes)?)?;
        sums.push_str(&format!("{}  {}\n", m.digest, m.file));
    }
    Ok(sums)
}

pub fn assemble(path: &str, run: Option<&str>) -> Result<()> {
    let dir = Path::new(path);
    let version = version::verify(None)?;
    let sums = validate(
        dir,
        &version,
        &git(&["rev-parse", "HEAD"])?,
        &toolchain()?,
        run.unwrap_or(&run_id()),
    )?;
    fs::write(dir.join("SHA256SUMS"), &sums)?;
    fs::copy("install.sh", dir.join("install.sh"))?;
    fs::copy("install.ps1", dir.join("install.ps1"))?;
    print!("{sums}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image(suffix: &str) -> Vec<u8> {
        let mut bytes = vec![0; 64];
        if suffix.starts_with("windows-") {
            bytes.resize(90, 0);
            bytes[..2].copy_from_slice(b"MZ");
            bytes[60] = 64;
            bytes[64..68].copy_from_slice(b"PE\0\0");
            bytes[68..70].copy_from_slice(if suffix.ends_with("-arm64") {
                &[0x64, 0xaa]
            } else {
                &[0x64, 0x86]
            });
            bytes[88..].copy_from_slice(&[0x0b, 0x02]);
        } else if suffix.starts_with("linux-") {
            bytes[..6].copy_from_slice(b"\x7fELF\x02\x01");
            bytes[18] = if suffix.ends_with("-arm64") { 183 } else { 62 };
        } else {
            bytes[..8].copy_from_slice(&[
                0xcf,
                0xfa,
                0xed,
                0xfe,
                if suffix.ends_with("-arm64") { 12 } else { 7 },
                0,
                0,
                1,
            ]);
        }
        bytes
    }

    #[test]
    fn manifest_uses_lowercase_sha256() {
        let m = manifest(b"abc", "2.1.0", "linux-x64", "target", "abcdef", "rustc");
        assert_eq!(
            m.digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn all_archives_one_revision_or_nothing() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let check = || validate(dir, "2.1.0", "abcdef", "rustc", &run_id());
        for &(suffix, target) in TARGETS {
            assert!(check().is_err());
            let bytes = pack(suffix, &image(suffix))?;
            assert_eq!(bytes, pack(suffix, &image(suffix))?);
            let m = manifest(&bytes, "2.1.0", suffix, target, "abcdef", "rustc");
            fs::write(dir.join(&m.file), &bytes)?;
            fs::write(
                dir.join(format!("{suffix}.json")),
                serde_json::to_string(&m)?,
            )?;
        }
        assert_eq!(check()?.lines().count(), TARGETS.len());
        for (sha, rust, run) in [
            ("bad", "rustc", run_id()),
            ("abcdef", "wrong", run_id()),
            ("abcdef", "rustc", "other run".to_owned()),
        ] {
            assert!(validate(dir, "2.1.0", sha, rust, &run).is_err());
        }
        let name = archive_name("2.1.0", "linux-arm64");
        fs::write(dir.join(name), b"broken")?;
        assert!(
            check()
                .unwrap_err()
                .to_string()
                .contains("checksum mismatch")
        );
        Ok(())
    }

    #[test]
    fn rejects_wrong_architecture_even_with_valid_digest() {
        for &(suffix, _) in TARGETS {
            for &(other, _) in TARGETS {
                assert_eq!(check_cpu(suffix, &image(other)).is_ok(), suffix == other);
            }
        }
        assert!(check_cpu("linux-x64", b"").is_err());
    }
}
