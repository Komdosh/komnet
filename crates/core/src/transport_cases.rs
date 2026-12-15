use super::*;
use std::os::unix::fs::PermissionsExt;
const FATAL: &str = "fatal: Could not read from remote repository.";
fn recorded(age: i64) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("lock");
    let at = Utc::now() - chrono::Duration::seconds(age);
    fs::write(
        &p,
        json!({"host":host(),"pid":std::process::id(),"acquiredAt":at.to_rfc3339()}).to_string(),
    )
    .unwrap();
    (d, p)
}
fn timeout_check(trap: &str) -> bool {
    let d = tempfile::tempdir().unwrap();
    let script = d.path().join("fake-git");
    fs::write(
        &script,
        format!("#!/bin/sh\ntrap '{trap}' TERM\ntouch started held\nwhile :; do sleep 2; done\n"),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let e = execute(
        script.to_str().unwrap(),
        d.path(),
        &["fetch"],
        Duration::from_millis(450),
        Duration::from_millis(400),
    )
    .unwrap_err();
    assert!(e.to_string().contains("timed out"));
    assert!(d.path().join("started").exists());
    d.path().join("held").exists()
}
#[test]
fn forced_kill_after_ignored_term() {
    let start = Instant::now();
    assert!(timeout_check(""));
    assert!(start.elapsed() >= Duration::from_millis(850));
}
#[test]
fn k173_push_jitter() {
    let set: BTreeSet<_> = (0..100).map(|_| backoff(120, 100, 15000)).collect();
    assert!(set.len() > 1);
    assert!(*set.last().unwrap() < 15000);
    assert!((0..100).all(|_| backoff(1, 100, 15000) < 100));
}
#[test]
fn k188_concise() {
    assert_eq!(
        concise(
            "did not converge after 3 attempts: git push failed (128): Permission denied (publickey)."
        ),
        "Permission denied (publickey)."
    );
}
#[test]
fn k189_transport() {
    assert_eq!(
        concise(&format!(
            "git push failed (128): {FATAL}\nPermission denied."
        )),
        "Permission denied."
    );
}
#[test]
fn k190_fallback() {
    assert_eq!(concise(&format!("git push failed (128): {FATAL}")), FATAL);
}
#[test]
fn k191_bound() {
    let x = concise(&"x".repeat(400));
    assert_eq!(x.chars().count(), 200);
    assert!(x.ends_with('…'));
}
#[test]
fn k192_plain() {
    for v in [json!("plain string"), V::Null] {
        assert_eq!(concise(s(&v)), s(&v))
    }
}
#[test]
fn k193_skip() {
    assert_eq!(
        first_meaningful_line(&format!("\n \n{FATAL}\nreal cause")),
        Some("real cause")
    );
}
#[test]
fn k194_preamble() {
    let msg = format!("server said: {FATAL}");
    assert_eq!(first_meaningful_line(&msg), Some(msg.as_str()));
}
#[test]
fn k195_no_cause() {
    for v in ["", "\n  \n", FATAL] {
        assert_eq!(first_meaningful_line(v), None)
    }
}
#[test]
fn k323_term() {
    assert!(!timeout_check("unlink held; exit 143"));
}
#[test]
fn k326_live_lock() {
    let (_dir, p) = recorded(7200);
    let r = Lock::inspect_at(&p, Utc::now().timestamp_millis() - 604800000).unwrap();
    assert_eq!(r["alive"], true);
    assert_eq!(r["stale"], false);
}
#[test]
fn k327_preboot() {
    let (_dir, p) = recorded(7200);
    let r = Lock::inspect_at(&p, Utc::now().timestamp_millis() - 600000).unwrap();
    assert_eq!(r["alive"], true);
    assert_eq!(r["stale"], true);
    let before = chrono::DateTime::from_timestamp_millis(boot_ms() - 3600000).unwrap();
    fs::write(
        &p,
        json!({"pid":std::process::id(),"host":host(),"acquiredAt":before.to_rfc3339()})
            .to_string(),
    )
    .unwrap();
    let guard = Lock::acquire(&p).unwrap();
    assert_eq!(Lock::inspect(&p).unwrap()["stale"], false);
    drop(guard);
    assert!(!p.exists());
}
#[test]
fn k328_new_empty() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("lock");
    fs::write(&p, "").unwrap();
    assert_eq!(Lock::inspect(&p).unwrap()["stale"], false);
}
