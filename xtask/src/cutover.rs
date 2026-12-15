//! Inspect the Git index, including staged content, so an ignored build output
//! cannot mask a tracked copy of the retired application.
use crate::capture;
use anyhow::{Result, bail, ensure};
use std::path::Path;
use std::process::Command;

fn check(path: &str, bytes: &[u8]) -> Result<()> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let ext = name.rsplit('.').next().unwrap_or("");
    ensure!(
        !matches!(
            ext,
            "ts" | "tsx"
                | "mts"
                | "cts"
                | "tsbuildinfo"
                | "mjs"
                | "cjs"
                | "js"
                | "jsx"
                | "node"
                | "wasm"
                | "tgz"
                | "zip"
                | "gz"
                | "map"
        ) && !name.starts_with("tsconfig")
            && !name.starts_with(".prettier")
            && !matches!(
                path,
                "package.json" | "pnpm-workspace.yaml" | "pnpm-lock.yaml" | ".node-version"
            )
            && !path.split('/').any(|part| matches!(
                part,
                "node_modules" | ".tsbuild" | "dist-bin" | "vendor" | "dist"
            )),
        "retired source, tooling or bundled output: {path}"
    );
    ensure!(
        !bytes.starts_with(b"\x7fELF")
            && !bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
            && !bytes.starts_with(b"MZ")
            && !bytes.starts_with(b"PK\x03\x04")
            && !bytes.starts_with(&[31, 139]),
        "unexpected binary in the release tree: {path}"
    );
    if path.starts_with("tasks/")
        || path.starts_with("docs/adr/")
        || path == "CHANGELOG.md"
        || path.starts_with("tests/compat/")
        || path == "xtask/src/cutover.rs"
    {
        return Ok(());
    }
    let text = String::from_utf8_lossy(bytes);
    for marker in [
        "build-binary.mjs",
        "release-version.mjs",
        "watch-inbox.mjs",
        "await-reply.mjs",
        "queue-request.mjs",
        "replies.mjs",
        "pnpm ",
        "pnpm/",
        "tsc --build",
        "postject",
        "esbuild",
        "oxlint",
        "tsbuildinfo",
        "packages/cli/dist/bin.js",
        "packages/daemon/dist/bin.js",
        "packages/mcp/dist/bin.js",
        "NODE_SEA_BLOB",
    ] {
        ensure!(
            !(text.contains(marker) && !((path == "packaging/native.sh") && (marker == "pnpm "))),
            "stale invocation or legacy tooling {marker:?} in {path}"
        );
    }
    if path == ".github/workflows/native.yml" || path == "packaging/native.sh" {
        ensure!(
            !text.contains("setup-node")
                && !text.contains("npm install")
                && !text.contains("node --"),
            "native gate requires Node: {path}"
        );
    }
    Ok(())
}

pub fn guard_at(root: &Path) -> Result<()> {
    let paths = capture(
        Command::new("git")
            .current_dir(root)
            .args(["ls-files", "-z"]),
    )?;
    ensure!(!paths.is_empty(), "no tracked files to verify");
    let mut failures = Vec::new();
    for path in paths.split_terminator('\0') {
        let out = Command::new("git")
            .current_dir(root)
            .args(["show", &format!(":{path}")])
            .output()?;
        ensure!(out.status.success(), "cannot read index entry {path}");
        if let Err(e) = check(path, &out.stdout) {
            failures.push(e.to_string());
        }
    }
    if !failures.is_empty() {
        bail!("{}", failures.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn planted_legacy_index_entry_blocks_even_when_worktree_cleaned() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let git = |args: &[&str]| {
            capture(
                Command::new("git")
                    .current_dir(root)
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .args(args),
            )
        };
        git(&["init", "--quiet"])?;
        std::fs::write(root.join("native.rs"), "fn main() {}")?;
        git(&["add", "native.rs"])?;
        guard_at(root)?;
        std::fs::write(root.join("legacy.d.ts"), "declare class Legacy {}")?;
        git(&["add", "legacy.d.ts"])?;
        std::fs::remove_file(root.join("legacy.d.ts"))?;
        assert!(
            guard_at(root)
                .unwrap_err()
                .to_string()
                .contains("legacy.d.ts")
        );
        Ok(())
    }

    #[test]
    fn blocks_legacy_tools_and_invocations() {
        for path in [
            "x.ts",
            "x.tsx",
            "x.mts",
            "x.cts",
            "x.d.ts",
            "tsconfig.base.json",
            "tools/x.js",
            "vendor/app",
            "dist/program",
            "engine.wasm",
            "legacy.tar.gz",
        ] {
            assert!(check(path, b"").is_err(), "{path}");
        }
        assert!(check("plugins/codex/README.md", b"node queue-request.mjs").is_err());
        assert!(check(".github/workflows/native.yml", b"actions/setup-node@v7").is_err());
        assert!(check("bin/application", b"\x7fELF").is_err());
        assert!(check("docs/adr/0010.md", b"pnpm install").is_ok());
    }
}
