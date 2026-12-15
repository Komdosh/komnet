//! npm distribution is deliberately separate from the native dependency graph.
use crate::{archive, capture, run, version};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const PLATFORMS: &[&str] = &[
    "darwin-x64",
    "darwin-arm64",
    "linux-x64-gnu",
    "linux-arm64-gnu",
    "linux-x64-musl",
    "linux-arm64-musl",
    "win32-x64",
    "win32-arm64",
];
const LIBRARIES: &[&str] = &["protocol", "core", "daemon", "mcp", "cli"];

fn platform_name(suffix: &str) -> String {
    format!("@komnet/komnet-{suffix}")
}

fn platform_manifest(suffix: &str, version: &str) -> Result<Value> {
    ensure!(
        PLATFORMS.contains(&suffix),
        "unsupported npm platform: {suffix}"
    );
    let mut split = suffix.split('-');
    let executable = if suffix.starts_with("win32-") {
        "komnet.exe"
    } else {
        "komnet"
    };
    let mut doc = json!({
        "name":platform_name(suffix),"version":version,"license":"MIT",
        "description":"Native komnet executable and Node-API bindings",
        "repository":{"type":"git","url":"git+https://github.com/Komdosh/komnet.git"},
        "engines":{"node":">=24.0.0"},"publishConfig":{"access":"public"},
        "os":[split.next().unwrap()],"cpu":[split.next().unwrap()],
        "files":[executable,"komnet.node","LICENSE"]
    });
    if let Some(libc) = split.next() {
        doc["libc"] = json!([if libc == "gnu" { "glibc" } else { "musl" }]);
    }
    Ok(doc)
}

fn library_manifest(mut doc: Value, version: &str) -> Result<Value> {
    ensure!(doc["version"] == version, "stale manifest");
    if let Some(dependencies) = doc["dependencies"].as_object_mut() {
        dependencies.remove("yaml");
        for (name, dep) in dependencies.iter_mut() {
            if name.starts_with("@komnet/") {
                ensure!(
                    LIBRARIES
                        .iter()
                        .any(|lib| name == &format!("@komnet/{lib}")),
                    "unexpected workspace dependency {name}"
                );
                *dep = json!(version);
            }
        }
        ensure!(
            !dependencies
                .values()
                .any(|v| v.as_str().is_some_and(|s| s.starts_with("workspace:"))),
            "unresolved workspace dependency"
        );
    }
    doc["files"] = json!(["dist", "README.md", "LICENSE"]);
    doc["optionalDependencies"] = json!(
        PLATFORMS
            .iter()
            .map(|suffix| (platform_name(suffix), version))
            .collect::<BTreeMap<_, _>>()
    );
    Ok(doc)
}

#[derive(Deserialize)]
struct Surface {
    exports: Vec<String>,
    declarations: String,
    #[serde(default)]
    interop: String,
}

fn loader(version: &str) -> String {
    r#"import { createRequire } from 'node:module';
import { arch, platform, report } from 'node:process';

export const requireNative = createRequire(import.meta.url);
if (!['linux', 'darwin', 'win32'].includes(platform) || !['x64', 'arm64'].includes(arch)) {
  throw new Error('komnet has no native package for ' + platform + '/' + arch + '. See the source installation instructions.');
}
const libc = platform === 'linux' ? (report.getReport().header.glibcVersionRuntime ? '-gnu' : '-musl') : '';
const pkg = '@komnet/komnet-' + platform + '-' + arch + libc;
let binding;
let executable;
try {
  if (requireNative(pkg + '/package.json').version !== '@VERSION@') throw new Error('version mismatch');
  binding = requireNative.resolve(pkg + '/komnet.node');
  executable = requireNative.resolve(pkg + (platform === 'win32' ? '/komnet.exe' : '/komnet'));
} catch (cause) {
  throw new Error('Install ' + pkg + '@@VERSION@ or reinstall komnet with npm --include=optional.', { cause });
}
export { binding, executable };
"#.replace("@VERSION@",version)
}

fn index(surface: &Surface) -> Result<String> {
    ensure!(
        !surface.declarations.trim().is_empty(),
        "missing declaration surface"
    );
    ensure!(
        !surface.exports.is_empty() || !surface.interop.is_empty(),
        "missing runtime surface"
    );
    let identifier = regex::Regex::new(r"^[A-Za-z_$][A-Za-z0-9_$]*$")?;
    let mut unique = BTreeSet::new();
    for symbol in &surface.exports {
        ensure!(
            identifier.is_match(symbol) && unique.insert(symbol),
            "invalid or duplicated export {symbol}"
        );
    }
    let mut module = String::from(
        "import { binding, requireNative } from './platform.js';\nconst native = requireNative(binding);\n",
    );
    if !surface.exports.is_empty() {
        let symbols = surface.exports.join(", ");
        module.push_str(&format!("for (const name of {}) {{\n  if (!(name in native)) throw new Error('Missing native export ' + name);\n}}\nexport const {{ {symbols} }} = native;\n",serde_json::to_string(&surface.exports)?));
    }
    module.push_str(&surface.interop);
    module.push('\n');
    Ok(module)
}

fn shim(lib: &str) -> Result<String> {
    let args: &[&str] = match lib {
        "daemon" => &["daemon", "run"],
        "mcp" => &["mcp"],
        "cli" => &[],
        _ => bail!("unexpected executable for {lib}"),
    };
    Ok(format!(
        r#"#!/usr/bin/env node
import {{ spawnSync }} from 'node:child_process';
import {{ executable }} from './platform.js';
const args = [...{}, ...process.argv.slice(2)];
if (process.platform === 'win32') {{
  const child = spawnSync(executable, args, {{ stdio: 'inherit', windowsHide: true }});
  if (child.error) throw child.error;
  process.exitCode = child.status ?? 1;
}} else {{
  process.execve(executable, [executable, ...args], process.env);
}}
"#,
        serde_json::to_string(args)?
    ))
}

fn pack(dir: &Path, doc: &Value, dest: &Path) -> Result<()> {
    fs::copy("LICENSE", dir.join("LICENSE"))?;
    fs::write(
        dir.join("package.json"),
        serde_json::to_string_pretty(doc)? + "\n",
    )?;
    let result = capture(
        Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" })
            .args(["pack", "--ignore-scripts", "--json", "--pack-destination"])
            .arg(dest)
            .current_dir(dir),
    )?;
    let record: Value = serde_json::from_str(&result)?;
    let file = record[0]["filename"]
        .as_str()
        .context("missing npm pack filename")?;
    ensure!(
        record[0]["version"] == doc["version"]
            && record[0]["name"] == doc["name"]
            && dest.join(file).is_file(),
        "unexpected npm pack output"
    );
    println!("{file} {}", record[0]["integrity"]);
    Ok(())
}

fn platform(version: &str, dest: &Path, prebuilt: bool) -> Result<()> {
    let host = archive::native()?;
    let suffix = if host.starts_with("linux") {
        format!(
            "{host}-{}",
            if cfg!(target_env = "musl") {
                "musl"
            } else {
                "gnu"
            }
        )
    } else {
        host.replace("windows-", "win32-")
    };
    let dir = tempfile::tempdir()?;
    let binary = if prebuilt {
        ensure!(
            cfg!(all(target_os = "linux", target_env = "gnu")),
            "only glibc builds use the isolated sysroot"
        );
        let binary = archive::target_dir()?.join("release/komnet");
        archive::check_cpu(host, &fs::read(&binary)?)?;
        archive::smoke(&binary, version)?;
        binary
    } else {
        let binary = archive::build_binary()?;
        run(Command::new("cargo").args(["build", "--locked", "--release", "-p", "komnet-node"]))?;
        binary
    };
    let file = if cfg!(windows) {
        "komnet_node.dll"
    } else if cfg!(target_os = "macos") {
        "libkomnet_node.dylib"
    } else {
        "libkomnet_node.so"
    };
    let binding = archive::target_dir()?.join(format!("release/{file}"));
    archive::check_cpu(host, &fs::read(&binding)?)?;
    fs::copy(binary, dir.path().join(archive::executable(host)))?;
    fs::copy(binding, dir.path().join("komnet.node"))?;
    let load = "const binding = require('./komnet.node'); if (!Object.keys(binding).length) throw new Error('empty native module')";
    run(Command::new("node")
        .args(["-e", load])
        .current_dir(dir.path()))?;
    pack(dir.path(), &platform_manifest(&suffix, version)?, dest)
}

fn libraries(version: &str, dest: &Path) -> Result<()> {
    for lib in LIBRARIES {
        let (interop, declarations) = crate::surface::generate(lib, version)?;
        let surface = Surface {
            interop,
            declarations,
            exports: vec![],
        };
        let source = Path::new("packages").join(lib);
        let doc = library_manifest(
            serde_json::from_slice(&fs::read(source.join("package.json"))?)?,
            version,
        )?;
        let tmp = tempfile::tempdir()?;
        let dist = tmp.path().join("dist");
        fs::create_dir(&dist)?;
        fs::copy(source.join("README.md"), tmp.path().join("README.md"))?;
        fs::write(dist.join("platform.js"), loader(version))?;
        fs::write(dist.join("index.js"), index(&surface)?)?;
        fs::write(dist.join("index.d.ts"), surface.declarations)?;
        if doc.get("bin").is_some() {
            let bin = dist.join("bin.js");
            fs::write(&bin, shim(lib)?)?;
            #[cfg(unix)]
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))?;
        }
        run(Command::new("node")
            .arg("--check")
            .arg(dist.join("index.js")))?;
        pack(tmp.path(), &doc, dest)?;
    }
    Ok(())
}

pub fn build(args: &[&str]) -> Result<()> {
    let version = version::verify(None)?;
    fs::create_dir_all("dist-bin/npm")?;
    let dest = std::env::current_dir()?.join("dist-bin/npm");
    match args {
        ["--platform-only"] => platform(&version, &dest, false),
        ["--glibc-prebuilt"] => platform(&version, &dest, true),
        ["--libraries-only"] => libraries(&version, &dest),
        [] => {
            platform(&version, &dest, false)?;
            libraries(&version, &dest)
        }
        _ => {
            bail!("usage: cargo xtask npm [--platform-only | --libraries-only | --glibc-prebuilt]")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_optional_deps_and_cross_package_pins() -> Result<()> {
        for version in ["2.1.0", "2.1.1", "3.0.0"] {
            for lib in LIBRARIES {
                let mut doc: Value = serde_json::from_slice(&fs::read(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join(format!("../packages/{lib}/package.json")),
                )?)?;
                doc["version"] = json!(version);
                let out = library_manifest(doc, version)?;
                assert_eq!(
                    out["optionalDependencies"].as_object().unwrap().len(),
                    PLATFORMS.len()
                );
                for platform in PLATFORMS {
                    let p = platform_manifest(platform, version)?;
                    assert_eq!(p["version"], version);
                    assert_eq!(
                        out["optionalDependencies"][p["name"].as_str().unwrap()],
                        version
                    );
                    if platform.starts_with("linux") {
                        assert_eq!(
                            p["libc"][0],
                            if platform.ends_with("gnu") {
                                "glibc"
                            } else {
                                "musl"
                            }
                        );
                    } else {
                        assert!(p.get("libc").is_none());
                    }
                }
                if let Some(deps) = out["dependencies"].as_object() {
                    for (name, pin) in deps {
                        if name.starts_with("@komnet/") {
                            assert_eq!(pin, version);
                        }
                    }
                }
                assert!(!out.to_string().contains("workspace:"));
            }
        }
        assert!(platform_manifest("linux-mips", "2.1.0").is_err());
        Ok(())
    }

    #[test]
    fn refuse_empty_surface_and_unknown_exec() {
        let empty = Surface {
            declarations: "".into(),
            interop: "".into(),
            exports: vec![],
        };
        assert!(index(&empty).is_err());
        assert!(shim("protocol").is_err());
        assert!(shim("daemon").unwrap().contains("[\"daemon\",\"run\"]"));
        assert!(shim("mcp").unwrap().contains("[\"mcp\"]"));
        assert!(loader("2.1.0").contains("@2.1.0"));
    }
}
