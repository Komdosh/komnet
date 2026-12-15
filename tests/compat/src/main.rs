use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
};

#[derive(Deserialize)]
struct Case {
    id: String,
    suite: String,
    test: String,
    replacement: String,
}

fn cases() -> Result<Vec<Case>> {
    let rows = csv::Reader::from_reader(include_bytes!("../../../tasks/cases.csv").as_slice())
        .deserialize()
        .collect::<Result<Vec<Case>, _>>()?;
    ensure!(rows.len() == 451, "baseline case count changed");
    for (index, c) in rows.iter().enumerate() {
        ensure!(
            c.id == format!("K{:03}", index + 1),
            "unexpected case {}",
            c.id
        );
    }
    Ok(rows)
}

fn legacy(rows: &[Case], log: &str) -> Result<()> {
    let mut counts = BTreeMap::new();
    let mut suite = "";
    for line in log.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("▶ ") {
            suite = name;
        }
        if let Some(result) = line.strip_prefix("✔ ") {
            let name = result.rsplit_once(" (").context("missing duration")?.0;
            if name != suite {
                *counts.entry((suite, name)).or_insert(0) += 1;
            }
        }
    }
    for row in rows {
        let count = counts.entry((&row.suite, &row.test)).or_insert(0);
        ensure!(
            *count > 0,
            "{} missing {} / {}",
            row.id,
            row.suite,
            row.test
        );
        *count -= 1;
    }
    for stat in [
        "tests 451",
        "suites 89",
        "pass 451",
        "fail 0",
        "cancelled 0",
        "skipped 0",
        "todo 0",
    ] {
        ensure!(
            log.lines().any(|l| l.trim() == format!("ℹ {stat}")),
            "missing {stat}"
        );
    }
    println!(
        "Verified all {} reference cases by suite and test name",
        rows.len()
    );
    Ok(())
}

fn ledger(rows: &[Case], log: &str, partial: bool) -> Result<usize> {
    let mut ok = HashSet::new();
    for line in log.lines() {
        if let Some(test) = line
            .strip_prefix("test ")
            .and_then(|l| l.strip_suffix(" ... ok"))
        {
            if test.rsplit("::").next().is_some_and(|s| {
                s.starts_with('k') && s.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            }) {
                ensure!(ok.insert(test), "duplicate case test {test}");
            }
        } else if line.ends_with(" ... FAILED")
            || line.contains(" ... ignored")
            || line.starts_with("test result: FAILED")
        {
            bail!("{line}")
        }
    }
    let mut n = 0;
    for row in rows {
        let selector = row.replacement.trim();
        if selector.is_empty() && partial {
            continue;
        }
        ensure!(
            selector
                .rsplit("::")
                .next()
                .unwrap_or("")
                .starts_with(&format!("{}_", row.id.to_lowercase())),
            "{} missing or invalid selector",
            row.id
        );
        ensure!(
            ok.contains(selector),
            "{} replacement did not pass: {selector}",
            row.id
        );
        n += 1;
    }
    ensure!(n > 0, "no verified replacements");
    Ok(n)
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mode = args
        .next()
        .context("use legacy <pnpm verify log> or ledger <cargo test log> [--partial]")?;
    let log = fs::read_to_string(args.next().context("missing test transcript")?)?;
    let rows = cases()?;
    match mode.as_str() {
        "legacy" => legacy(&rows, &log),
        "ledger" => {
            let partial = args.next().as_deref() == Some("--partial");
            let n = ledger(&rows, &log, partial)?;
            println!("{} of {} cases mapped and passed", n, rows.len());
            Ok(())
        }
        _ => bail!("unknown verification mode {mode}"),
    }
}

#[test]
fn rejects_missing_changed_skipped_and_vacuous_results() {
    let mut rows = cases().unwrap();
    rows.truncate(1);
    rows[0].replacement = "delivery::k001_example".into();
    assert!(ledger(&rows, "test delivery::k001_example ... ok", false).is_ok());
    for log in [
        "",
        "test delivery::k001_changed ... ok",
        "test delivery::k001_example ... ignored",
        "test delivery::k001_example ... FAILED",
    ] {
        assert!(ledger(&rows, log, false).is_err());
    }
    rows[0].replacement.clear();
    assert!(ledger(&rows, "", true).is_err());
}
