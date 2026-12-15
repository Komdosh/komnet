use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use chrono::{NaiveDate, Utc};
use regex::Regex;
use semver::Version;
use serde::Serialize;
use serde_json::Value;
use toml_edit::{DocumentMut, value};

use crate::{capture, git};

pub const JSON_SITES: &[&str] = &[
    "packages/protocol/package.json",
    "packages/core/package.json",
    "packages/daemon/package.json",
    "packages/mcp/package.json",
    "packages/cli/package.json",
    "plugins/codex/.codex-plugin/plugin.json",
    "plugins/codex-gateway/.codex-plugin/plugin.json",
    "server.json",
];

const CRATES: &[&str] = &[
    "komnet-cli",
    "komnet-mcp",
    "komnet-daemon",
    "komnet-core",
    "komnet-protocol",
    "komnet-node",
    "komnet-compat",
    "xtask",
];

pub const FIRST_RUST: &str = "2.1.0";

pub fn stable(s: &str) -> Result<Version> {
    let v = Version::parse(s).with_context(|| format!("invalid version: {s}"))?;
    ensure!(
        v.pre.is_empty() && v.build.is_empty(),
        "expected a stable version, got {s}"
    );
    Ok(v)
}

fn current_in(doc: &DocumentMut) -> Result<String> {
    let version = doc
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("version"))
        .and_then(|s| s.as_str())
        .context("missing workspace.package.version")?;
    stable(version)?;
    Ok(version.to_owned())
}

pub fn current() -> Result<String> {
    current_in(&fs::read_to_string("Cargo.toml")?.parse()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    None,
    Patch,
    Feature,
    Breaking,
}

fn classify(message: &str) -> Level {
    use std::sync::LazyLock;
    static SUBJECT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([a-zA-Z0-9_]+)(?:\([^)]*\))?(!)?:\s").unwrap());
    if message
        .lines()
        .any(|l| l.starts_with("BREAKING CHANGE:") || l.starts_with("BREAKING-CHANGE:"))
    {
        return Level::Breaking;
    }
    let Some(c) = SUBJECT.captures(message.lines().next().unwrap_or_default()) else {
        return Level::None;
    };
    if c.get(2).is_some() {
        return Level::Breaking;
    }
    match c[1].to_ascii_lowercase().as_str() {
        "feat" => Level::Feature,
        "fix" | "perf" => Level::Patch,
        _ => Level::None,
    }
}

fn auto(level: Level) -> &'static str {
    match level {
        Level::None => "none",
        Level::Patch | Level::Feature => "patch",
        Level::Breaking => "manual",
    }
}

fn bump(current: &str, level: Level) -> Result<String> {
    let mut v = stable(current)?;
    let increment = |n: u64| n.checked_add(1).context("version overflow");
    match level {
        Level::None => (),
        Level::Patch => v.patch = increment(v.patch)?,
        Level::Breaking if v.major > 0 => v = Version::new(increment(v.major)?, 0, 0),
        Level::Feature | Level::Breaking => v = Version::new(v.major, increment(v.minor)?, 0),
    }
    Ok(v.to_string())
}

#[derive(Clone, Debug, Serialize)]
struct Commit {
    sha: String,
    subject: String,
    level: Level,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Decision {
    last_tag: Option<String>,
    current: String,
    level: Level,
    auto: &'static str,
    next: String,
    releasable: bool,
    requires_manual: bool,
    reason: String,
    commits: Vec<Commit>,
    releasable_commits: Vec<Commit>,
}

fn decide() -> Result<Decision> {
    ensure!(
        git(&["rev-parse", "--is-shallow-repository"])? == "false",
        "fetch complete git history and tags before deciding a version"
    );
    let tags = git(&["tag", "--merged", "HEAD", "--list", "v*"])?;
    let last_tag = if tags.is_empty() {
        None
    } else {
        Some(git(&["describe", "--tags", "--abbrev=0", "--match", "v*"])?)
    };
    let range = last_tag
        .as_ref()
        .map_or_else(|| "HEAD".to_string(), |tag| format!("{tag}..HEAD"));
    // Git commit messages may contain any separator except NUL.
    let bytes = capture(Command::new("git").args([
        "log",
        "--no-merges",
        "--format=%H%x00%B",
        "-z",
        &range,
    ]))?;
    let mut fields = bytes.split_terminator('\0');
    let mut commits = vec![];
    while let Some(sha) = fields.next() {
        let message = fields.next().context("missing git commit message")?;
        commits.push(Commit {
            sha: sha.get(..7).context("short git object id")?.to_owned(),
            subject: message.lines().next().unwrap_or_default().to_owned(),
            level: classify(message),
        });
    }
    let releasable_commits = commits
        .iter()
        .filter(|c| c.level != Level::None)
        .cloned()
        .collect();
    let level = commits.iter().map(|c| c.level).max().unwrap_or(Level::None);
    let current = current()?;
    let action = auto(level);
    let next = if action == "patch" {
        bump(&current, Level::Patch)?
    } else {
        current.clone()
    };
    let reason = match level {
        Level::Feature => "feature change → patch release",
        Level::Patch => "patch change → patch release",
        Level::Breaking => {
            "breaking change detected — run Auto Release manually with an explicit version"
        }
        Level::None => "nothing releasable since the last tag",
    }
    .to_owned();
    Ok(Decision {
        last_tag,
        current,
        level,
        auto: action,
        next,
        releasable: action == "patch",
        requires_manual: action == "manual",
        reason,
        commits,
        releasable_commits,
    })
}

fn rewrite_json(text: &str, old: &str, new: &str, count: usize) -> Result<String> {
    let doc: Value = serde_json::from_str(text)?;
    ensure!(
        doc["version"].is_string(),
        "no top-level \"version\" field to update"
    );
    let re = Regex::new(r#"("version"\s*:\s*")([^"]+)(")"#)?;
    let matches: Vec<_> = re.captures_iter(text).collect();
    ensure!(
        matches.len() == count,
        "expected {count} \"version\" fields, found {}",
        matches.len()
    );
    ensure!(
        doc["version"] == old && matches.iter().all(|c| &c[2] == old),
        "version drift: expected {old}"
    );
    if count == 2 {
        ensure!(
            doc["packages"][0]["version"] == old,
            "missing registry npm version pin"
        );
    }
    Ok(re
        .replace_all(text, |c: &regex::Captures<'_>| {
            format!("{}{new}{}", &c[1], &c[3])
        })
        .into_owned())
}

fn check_registry() -> Result<()> {
    let manifest: Value = serde_json::from_str(&fs::read_to_string("server.json")?)?;
    let cli: Value = serde_json::from_str(&fs::read_to_string("packages/cli/package.json")?)?;
    let p = &manifest["packages"][0];
    ensure!(
        manifest["name"] == "io.github.Komdosh/komnet"
            && manifest["name"] == cli["mcpName"]
            && manifest["repository"]["subfolder"] == "packages/cli"
            && manifest["packages"]
                .as_array()
                .is_some_and(|items| items.len() == 1)
            && p["identifier"] == "komnet"
            && p["identifier"] == cli["name"]
            && p["registryType"] == "npm"
            && p["runtimeHint"] == "npx"
            && p["packageArguments"][0]["value"] == "mcp"
            && p["transport"]["type"] == "stdio",
        "registry metadata does not advertise the komnet stdio server"
    );
    Ok(())
}

fn edit_lockfile(text: &str, old: &str, new: &str) -> Result<String> {
    let mut lock: DocumentMut = text.parse()?;
    let packages = lock
        .get_mut("package")
        .and_then(|v| v.as_array_of_tables_mut())
        .context("no lockfile packages")?;
    let mut seen = BTreeSet::new();
    for package in packages.iter_mut() {
        if package.contains_key("source") {
            continue;
        }
        let name = package
            .get("name")
            .and_then(|n| n.as_str())
            .context("package without name")?
            .to_owned();
        ensure!(
            seen.insert(name.clone()) && CRATES.contains(&name.as_str()),
            "unexpected workspace package: {name}"
        );
        ensure!(
            package["version"].as_str() == Some(old),
            "version drift in Cargo.lock for {name}"
        );
        package["version"] = value(new);
    }
    ensure!(
        seen.len() == CRATES.len(),
        "missing workspace entries in Cargo.lock"
    );
    Ok(lock.to_string())
}

fn files(old: &str, new: &str) -> Result<BTreeMap<&'static str, String>> {
    let mut changes = BTreeMap::new();
    let mut cargo: DocumentMut = fs::read_to_string("Cargo.toml")?.parse()?;
    ensure!(current_in(&cargo)? == old, "version drift in Cargo.toml");
    cargo["workspace"]["package"]["version"] = value(new);
    changes.insert("Cargo.toml", cargo.to_string());
    changes.insert(
        "Cargo.lock",
        edit_lockfile(&fs::read_to_string("Cargo.lock")?, old, new)?,
    );
    for &file in JSON_SITES {
        let count = if file == "server.json" { 2 } else { 1 };
        let rewritten = rewrite_json(&fs::read_to_string(file)?, old, new, count)
            .with_context(|| format!("version drift in {file}"))?;
        changes.insert(file, rewritten);
    }
    check_registry()?;
    Ok(changes)
}

pub fn verify(expected: Option<&str>) -> Result<String> {
    let actual = current()?;
    let expected = expected.unwrap_or(&actual);
    ensure!(
        expected == actual,
        "version drift: Cargo.toml says {actual}, expected {expected}"
    );
    files(expected, expected)?;
    let metadata: Value = serde_json::from_str(&capture(Command::new("cargo").args([
        "metadata",
        "--no-deps",
        "--format-version=1",
        "--locked",
    ]))?)?;
    let crates = metadata["packages"]
        .as_array()
        .context("missing workspace members")?;
    ensure!(crates.len() == CRATES.len(), "workspace membership drift");
    for package in crates {
        let name = package["name"]
            .as_str()
            .context("unnamed workspace crate")?;
        let path = package["manifest_path"]
            .as_str()
            .context("missing package manifest")?;
        let manifest: DocumentMut = fs::read_to_string(path)?.parse()?;
        ensure!(
            CRATES.contains(&name)
                && package["version"] == expected
                && manifest["package"]["version"]
                    .get("workspace")
                    .and_then(|b| b.as_bool())
                    == Some(true),
            "version drift: {name} must inherit workspace.package.version"
        );
    }
    Ok(actual)
}

fn reference_base(text: &str) -> Option<&str> {
    text.lines().find_map(|line| {
        if !line.starts_with('[') {
            return None;
        }
        let (_, url) = line.split_once("]: ")?;
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return None;
        }
        url.split_once("/compare/")
            .or_else(|| url.split_once("/releases/"))
            .map(|(base, _)| base)
    })
}

fn update_links(text: &str, version: &str, previous: Option<&str>) -> String {
    let Some(base) = reference_base(text) else {
        return text.to_owned();
    };
    let link = match previous {
        Some(p) => format!("[{version}]: {base}/compare/{p}...v{version}"),
        None => format!("[{version}]: {base}/releases/tag/v{version}"),
    };
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    lines.retain(|l| !l.starts_with(&format!("[{version}]: ")));
    let i = if let Some(i) = lines.iter().position(|l| l.starts_with("[Unreleased]: ")) {
        lines[i] = format!("[Unreleased]: {base}/compare/v{version}...HEAD");
        i + 1
    } else {
        lines
            .iter()
            .position(|l| l.starts_with('[') && l.contains("]: "))
            .unwrap_or(lines.len())
    };
    lines.insert(i, link);
    lines.join("\n") + if text.ends_with('\n') { "\n" } else { "" }
}

fn section(text: &str, version: &str) -> Option<(usize, usize)> {
    let prefix = format!("## [{version}]");
    let mut offset = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        if start.is_some() && (line.starts_with("## [") || line.starts_with("[Unreleased]: ")) {
            return Some((start?, offset));
        }
        offset += line.len();
        if line.starts_with(&prefix) {
            start = Some(offset);
        }
    }
    start.map(|s| (s, text.len()))
}

pub fn notes(text: &str, version: &str) -> String {
    section(text, version)
        .map(|(s, e)| text[s..e].trim().to_owned())
        .unwrap_or_default()
}

fn changelog(
    text: &str,
    version: &str,
    today: &str,
    previous: Option<&str>,
    commits: &[Commit],
) -> Result<String> {
    ensure!(
        section(text, version).is_none(),
        "duplicate changelog section for {version}"
    );
    let (start, end) = section(text, "Unreleased").context("missing ## [Unreleased]")?;
    let prose = text[start..end].trim();
    let body = if prose.is_empty() || prose == "Nothing yet." {
        let mut sections = Vec::new();
        for (level, title) in [
            (Level::Breaking, "Breaking"),
            (Level::Feature, "Added"),
            (Level::Patch, "Fixed"),
        ] {
            let entries: Vec<_> = commits
                .iter()
                .filter(|c| c.level == level)
                .map(|c| format!("- {} ({})", c.subject, c.sha))
                .collect();
            if !entries.is_empty() {
                sections.push(format!("### {title}\n\n{}", entries.join("\n")));
            }
        }
        sections.join("\n\n")
    } else {
        prose.to_owned()
    };
    let mut updated = format!(
        "{}\nNothing yet.\n\n## [{version}] — {today}\n\n{body}\n",
        text[..start].trim_end().to_owned() + "\n"
    );
    if end < text.len() {
        updated.push('\n');
        updated.push_str(&text[end..]);
    }
    Ok(update_links(&updated, version, previous))
}

pub fn verify_changelog(text: &str) -> Result<()> {
    let mut sections = BTreeSet::new();
    let mut links = BTreeSet::new();
    let mut newest = None;
    for line in text.lines() {
        if let Some((version, _)) = line.strip_prefix("## [").and_then(|l| l.split_once(']')) {
            if version == "Unreleased" {
                continue;
            }
            stable(version)?;
            ensure!(
                sections.insert(version),
                "duplicate changelog section for {version}"
            );
            newest.get_or_insert(version);
        }
        if let Some((version, _)) = line.strip_prefix('[').and_then(|l| l.split_once("]: "))
            && version.starts_with(|c: char| c.is_ascii_digit())
        {
            ensure!(
                links.insert(version),
                "duplicate changelog reference for {version}"
            );
        }
    }
    ensure!(
        sections == links,
        "changelog references and sections differ"
    );
    let newest = newest.context("empty changelog")?;
    let base = reference_base(text).context("missing compare links")?;
    ensure!(
        text.lines()
            .filter(|l| l.starts_with("[Unreleased]: "))
            .eq([format!("[Unreleased]: {base}/compare/v{newest}...HEAD")]),
        "stale Unreleased reference"
    );
    Ok(())
}

fn validate_new(version: &str, current: &str) -> Result<()> {
    let target = stable(version)?;
    ensure!(
        target > stable(current)?,
        "new version must be greater than {current}"
    );
    for tag in git(&["tag", "--list", "v*"])?.lines() {
        if let Ok(existing) = stable(&tag[1..]) {
            ensure!(existing < target, "{tag} already exists or is newer");
        }
    }
    Ok(())
}

fn apply(version: &str, date: &str) -> Result<()> {
    let _ = NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
    ensure!(date.len() == 10, "date must be YYYY-MM-DD");
    let d = decide()?;
    ensure!(
        git(&["branch", "--show-current"])? == "main",
        "release edits require main"
    );
    verify(Some(&d.current))?;
    let log = fs::read_to_string("CHANGELOG.md")?;
    if version == d.current
        && section(&log, version).is_some()
        && git(&["tag", "--list", &format!("v{version}")])?.is_empty()
    {
        verify_changelog(&log)?;
        return Ok(());
    }
    validate_new(version, &d.current)?;
    if stable(&d.current)? < stable(FIRST_RUST)? {
        ensure!(
            version == FIRST_RUST,
            "first Rust release must be {FIRST_RUST}"
        );
        ensure!(
            notes(&log, "Unreleased")
                .to_ascii_lowercase()
                .contains("rust"),
            "write Rust migration notes under [Unreleased] first"
        );
    }
    let mut changes = files(&d.current, version)?;
    let next = changelog(
        &log,
        version,
        date,
        d.last_tag.as_deref(),
        &d.releasable_commits,
    )?;
    verify_changelog(&next)?;
    ensure!(!notes(&next, version).is_empty(), "empty release notes");
    changes.insert("CHANGELOG.md", next);
    let mut staged = Vec::new();
    for (path, text) in changes {
        let mut file = tempfile::NamedTempFile::new_in(
            Path::new(path)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?;
        std::io::Write::write_all(&mut file, text.as_bytes())?;
        file.as_file()
            .set_permissions(fs::metadata(path)?.permissions())?;
        staged.push((path, file));
    }
    for (path, file) in staged {
        file.persist(path)?;
    }
    verify(Some(version))?;
    Ok(())
}

pub fn run(args: &[&str]) -> Result<()> {
    match args {
        ["--check"] => println!("{}", serde_json::to_string_pretty(&decide()?)?),
        ["--apply", version] => apply(version, &Utc::now().date_naive().to_string())?,
        ["--apply", version, "--date", date] => apply(version, date)?,
        ["--verify"] | ["--verify", _] => {
            let version = verify(args.get(1).copied())?;
            println!("all version sites agree on {version}");
        }
        ["--notes"] | ["--notes", _] => {
            let current = current()?;
            let version = args.get(1).copied().unwrap_or(&current);
            stable(version)?;
            print!("{}", notes(&fs::read_to_string("CHANGELOG.md")?, version));
        }
        _ => bail!(
            "usage: cargo xtask version --check | --apply <version> [--date YYYY-MM-DD] | --verify [version] | --notes [version]"
        ),
    }
    Ok(())
}

#[cfg(test)]
#[path = "version_tests.rs"]
mod tests;
