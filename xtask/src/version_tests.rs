use super::*;
use Level::{Breaking, Feature, None as Quiet, Patch};

#[test]
fn k083_classifies_releasable_subjects() {
    for (subject, level) in [
        ("feat: add presence", Feature),
        ("fix: close sockets on shutdown", Patch),
        ("perf: cache the room index", Patch),
        ("fix(cli): tidy output", Patch),
        ("docs: fix a typo", Quiet),
        ("chore: bump deps", Quiet),
        ("ci: build on macos", Quiet),
        ("test: cover the scanner", Quiet),
        ("refactor: rename a helper", Quiet),
        ("style: reformat", Quiet),
        ("Merge branch 'x'", Quiet),
        ("Bump actions/checkout from 4 to 7", Quiet),
        ("ordinary text", Quiet),
    ] {
        assert_eq!(classify(subject), level, "{subject}");
    }
}

#[test]
fn k084_detects_breaking_changes() {
    for subject in [
        "feat!: drop v1",
        "feat(protocol)!: drop v1",
        "feat: something\n\nBREAKING CHANGE: new wire",
        "chore: x\n\nBREAKING CHANGE: y",
        "fix: x\nBREAKING-CHANGE: y",
    ] {
        assert_eq!(classify(subject), Breaking);
    }
}

#[test]
fn k085_pre_one_breaking_bumps_minor() {
    for (old, new) in [("0.1.0", "0.2.0"), ("0.4.2", "0.5.0"), ("1.4.2", "2.0.0")] {
        assert_eq!(bump(old, Breaking).unwrap(), new);
    }
}

#[test]
fn k086_conventional_bumps() {
    for (v, l, expected) in [
        ("0.1.0", Feature, "0.2.0"),
        ("0.1.3", Patch, "0.1.4"),
        ("1.2.3", Feature, "1.3.0"),
        ("1.2.3", Quiet, "1.2.3"),
    ] {
        assert_eq!(bump(v, l).unwrap(), expected);
    }
}

#[test]
fn k087_version_sites() {
    for name in ["protocol", "core", "daemon", "mcp", "cli"] {
        assert!(JSON_SITES.contains(&format!("packages/{name}/package.json").as_str()));
        assert!(CRATES.contains(&format!("komnet-{name}").as_str()));
    }
    for file in [
        "plugins/codex/.codex-plugin/plugin.json",
        "plugins/codex-gateway/.codex-plugin/plugin.json",
        "server.json",
    ] {
        assert!(JSON_SITES.contains(&file));
    }
    assert!(CRATES.contains(&"komnet-node"));
    assert!(CRATES.contains(&"xtask"));
    assert!(CRATES.contains(&"komnet-compat"));
}

#[test]
fn k088_registry_pins() {
    let manifest =
        r#"{"version": "0.7.1", "packages":[{"identifier":"komnet","version": "0.7.1"}]}"#;
    let bumped = rewrite_json(manifest, "0.7.1", "0.8.0", 2).unwrap();
    assert_eq!(bumped.matches("\"version\": \"0.8.0\"").count(), 2);
    assert!(!bumped.contains("0.7.1"));
}

#[test]
fn k089_one_versions_notes() {
    let log = "# C\n\n## [Unreleased]\n\nNothing yet.\n\n## [0.8.0] — 2026-09-01\n\n### Added\n\n- New.\n\n## [0.7.3] — 2026-08-17\n\n### Changed\n\n- Older.\n\n## [0.7.2] — 2026-08-16\n\n- Oldest.\n";
    assert_eq!(notes(log, "0.7.3"), "### Changed\n\n- Older.");
    assert_eq!(notes(log, "0.8.0"), "### Added\n\n- New.");
    assert_eq!(notes(log, "9.9.9"), "");
    assert_eq!(notes(&log.replace("0.7.3", "0X7X3"), "0.7.3"), "");
}

#[test]
fn k090_registry_field_count() {
    for (n, manifest) in [
        (1, r#"{"version":"0.7.1"}"#),
        (
            3,
            r#"{"version":"0.7.1","a":{"version":"0.7.1"},"b":{"version":"0.7.1"}}"#,
        ),
    ] {
        assert_eq!(
            rewrite_json(manifest, "0.7.1", "0.8.0", 2)
                .unwrap_err()
                .to_string(),
            format!("expected 2 \"version\" fields, found {n}")
        );
    }
}

#[test]
fn k091_reapplying_preserves_format() {
    let input = "{\n  \"name\": \"x\",\n  \"version\": \"0.1.0\"\n}\n";
    assert_eq!(rewrite_json(input, "0.1.0", "0.1.0", 1).unwrap(), input);
    assert_eq!(
        rewrite_json(input, "0.1.0", "0.2.0", 1).unwrap(),
        input.replace("0.1.0", "0.2.0")
    );
}

#[test]
fn k092_missing_version() {
    for input in [r#"{"name":"x"}"#, r#"{"pkg":{"version":"0.1.0"}}"#] {
        assert!(
            rewrite_json(input, "0.1.0", "0.2.0", 1)
                .unwrap_err()
                .to_string()
                .contains("no top-level")
        );
    }
}

#[test]
fn k093_blank_before_old_heading() {
    let text = "# C\n\n## [Unreleased]\n\nNew stuff.\n\n## [0.0.9] — 2026-01-01\n\nOld.\n";
    let next = changelog(text, "0.1.0", "2026-08-11", None, &[]).unwrap();
    assert_eq!(
        next,
        "# C\n\n## [Unreleased]\n\nNothing yet.\n\n## [0.1.0] — 2026-08-11\n\nNew stuff.\n\n## [0.0.9] — 2026-01-01\n\nOld.\n"
    );
}

#[test]
fn k094_authored_notes_win() {
    let text = "# C\n\n## [Unreleased]\n\n### Added\n\n- A real sentence.\n";
    let commits = [Commit {
        sha: "abc1234".into(),
        subject: "feat: x".into(),
        level: Feature,
    }];
    let next = changelog(text, "0.1.0", "2026-08-11", None, &commits).unwrap();
    assert!(next.contains("A real sentence."));
    assert!(!next.contains("feat: x"));
    let fallback = changelog(
        "## [Unreleased]\n\nNothing yet.\n",
        "0.1.0",
        "2026-08-11",
        None,
        &commits,
    )
    .unwrap();
    assert!(fallback.contains("### Added\n\n- feat: x (abc1234)"));
}

const LINKS: &str = "## [Unreleased]\n\nStuff.\n\n## [0.8.0] — 2026-01-01\n\nOld.\n\n[Unreleased]: https://github.com/acme/thing/compare/v0.8.0...HEAD\n[0.8.0]: https://github.com/acme/thing/compare/v0.7.3...v0.8.0\n";

#[test]
fn k095_version_link_created() {
    let next = changelog(LINKS, "0.8.1", "2026-08-30", Some("v0.8.0"), &[]).unwrap();
    assert!(next.contains("[0.8.1]: https://github.com/acme/thing/compare/v0.8.0...v0.8.1"));
    assert!(next.contains("[Unreleased]: https://github.com/acme/thing/compare/v0.8.1...HEAD"));
    assert!(next.contains("[0.8.0]: https://github.com/acme/thing/compare/v0.7.3...v0.8.0"));
    verify_changelog(&next).unwrap();
}

#[test]
fn k096_fork_url() {
    let text = LINKS.replace("github.com/acme/thing", "gitlab.example.com/me/fork");
    assert!(
        update_links(&text, "1.1.0", Some("v1.0.0"))
            .contains("[1.1.0]: https://gitlab.example.com/me/fork/compare/")
    );
}

#[test]
fn k097_first_release_link() {
    let text =
        "## [Unreleased]\n\n[Unreleased]: https://github.com/acme/thing/compare/v0.1.0...HEAD\n";
    assert!(
        update_links(text, "0.1.0", None)
            .contains("[0.1.0]: https://github.com/acme/thing/releases/tag/v0.1.0")
    );
}

#[test]
fn k098_idempotent_link() {
    let once = update_links(LINKS, "0.8.0", Some("v0.7.3"));
    assert_eq!(once, update_links(&once, "0.8.0", Some("v0.7.3")));
    assert_eq!(once.matches("[0.8.0]:").count(), 1);
}

#[test]
fn k099_no_reference_block() {
    let plain = "## [Unreleased]\n\nNothing yet.\n\n## [1.0.0] — 2026-01-01\n";
    assert_eq!(update_links(plain, "1.1.0", Some("v1.0.0")), plain);
}

#[test]
fn k100_repository_changelog_symmetry() {
    let log = include_str!("../../CHANGELOG.md");
    verify_changelog(log).unwrap();
    let newest = log
        .lines()
        .find(|line| line.starts_with("## [") && !line.starts_with("## [Unreleased]"))
        .unwrap()
        .split(']')
        .next()
        .unwrap();
    assert!(log.contains(&format!(
        "[Unreleased]: https://github.com/Komdosh/komnet/compare/v{}...HEAD",
        &newest[4..]
    )));
    assert!(verify_changelog(&log.replace("[0.1.0]:", "[0.1.0-missing]:")).is_err());
}

#[test]
fn k104_auto_patch_only() {
    assert_eq!(auto(Feature), "patch");
    assert_eq!(auto(Patch), "patch");
    assert_eq!(auto(Quiet), "none");
}

#[test]
fn k105_breaking_manual() {
    assert_eq!(auto(Breaking), "manual");
    assert_eq!(auto(classify("feat!: drop v1 protocol")), "manual");
    assert_eq!(auto(classify("chore: x\n\nBREAKING CHANGE: y")), "manual");
}

#[test]
fn k106_automatic_preserves_major_minor() {
    for version in ["0.1.0", "0.9.9", "1.4.2"] {
        let v = stable(version).unwrap();
        let bumped = stable(&bump(version, Patch).unwrap()).unwrap();
        assert_eq!((v.major, v.minor), (bumped.major, bumped.minor));
    }
}

#[test]
fn malformed_versions_and_overflow_fail() {
    for version in [
        "0.1",
        "1.2.-1",
        "9999999999999999999999.1.0",
        "1.0.0-rc.2",
        "1.0.0+build",
        "01.02.03",
        "v1.0.0",
        "1.2.3\n",
    ] {
        assert!(stable(version).is_err());
    }
    assert!(bump("0.1.18446744073709551615", Patch).is_err());
}
