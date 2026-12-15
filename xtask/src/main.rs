use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

mod archive;
mod cutover;
mod npm;
mod registry;
mod surface;
mod verify;
mod version;

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("running {command:?}"))?;
    ensure!(status.success(), "{command:?} exited {status}");
    Ok(())
}

fn capture(command: &mut Command) -> Result<String> {
    let output = command
        .output()
        .with_context(|| format!("running {command:?}"))?;
    ensure!(
        output.status.success(),
        "{command:?} exited {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn git(args: &[&str]) -> Result<String> {
    Ok(capture(Command::new("git").args(args))?
        .trim_end()
        .to_owned())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["cutover"] => cutover::guard_at(std::path::Path::new(".")),
        ["registry", dir] => registry::verify(dir),
        ["npm", args @ ..] => npm::build(args),
        [cmd @ ("verify-native" | "verify")]
        | [cmd @ ("verify-native" | "verify"), "--partial"] => {
            verify::verify(*cmd == "verify", args.len() == 2)
        }
        ["package"] | ["package", _] => archive::package(args.get(1).copied()),
        ["assemble", dir] | ["assemble", dir, _] => archive::assemble(dir, args.get(2).copied()),
        ["version", args @ ..] => version::run(args),
        _ => bail!("usage: cargo xtask version --check | verify-native | verify | package | npm"),
    }
}
