use super::*;

fn last_seen(minutes: i64, status: &str) -> (V, i64) {
    let clock = millis("2026-08-12T12:00:00.000Z").unwrap();
    let seen = chrono::DateTime::from_timestamp_millis(clock - minutes * 60_000).unwrap();
    (
        json!({"status":status,"lastSeen":seen.to_rfc3339(),"sessions":[]}),
        clock,
    )
}

#[test]
fn k124_activity_corrects_a_cold_card() {
    let (mut presence, clock) = last_seen(480, "live");
    presence["sessions"] = json!([{"id":"s1","since":presence["lastSeen"]}]);
    assert_eq!(status(&presence, None, clock), "away");
    assert_eq!(status(&presence, Some(clock - 60_000), clock), "live");
    assert_eq!(status(&presence, Some(clock - 480_000), clock), "stale");
}
#[test]
fn k125_departure_is_not_undone() {
    let (presence, clock) = last_seen(2, "away");
    assert_eq!(status(&presence, Some(clock - 300_000), clock), "away");
    assert_eq!(status(&presence, Some(clock - 120_000), clock), "away");
    assert_eq!(status(&presence, Some(clock - 60_000), clock), "live");
}
#[test]
fn k126_old_activity_and_future_skew() {
    let (presence, clock) = last_seen(480, "live");
    assert_eq!(status(&presence, Some(clock - 601_000), clock), "away");
    assert_eq!(status(&presence, Some(clock + 600_000), clock), "away");
    assert_eq!(status(&presence, Some(clock + 60_000), clock), "live");
}
#[test]
fn k135_git_author_roundtrip() {
    let binding = json!({"name":"Example","email":"example@test.invalid"});
    let agent = json!({"id":"example","gitAuthor":binding});
    let text = serde_yaml::to_string(&wire_card(agent)).unwrap();
    assert!(text.contains("git_author:"));
    assert_eq!(
        card(serde_yaml::from_str(&text).unwrap()).unwrap()["gitAuthor"],
        binding
    );
}
