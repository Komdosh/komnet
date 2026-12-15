use super::*;
const T: &str = "2026-08-12T10:00:00.000Z";
const LATER: &str = "2026-08-12T10:05:00.000Z";
fn sessions() -> V {
    reconcile(&V::Null, &json!({"session":"a","status":"live"}), T)
}
fn stale() -> V {
    json!({"sessions":[{"id":"old","since":"2026-08-10T00:00:00Z"}]})
}
fn roster() -> Vec<V> {
    vec![
        json!({"id":"alice","machine":{"id":"desk"}}),
        json!({"id":"bob","machine":{"id":"desk"}}),
        json!({"id":"carl","machine":{"id":"box"}}),
    ]
}
fn roundtrip(v: V) -> V {
    card(serde_yaml::from_str(&serde_yaml::to_string(&wire_card(v)).unwrap()).unwrap()).unwrap()
}
#[test]
fn k174_age() {
    let p = json!({"status":"live","lastSeen":T});
    let t = millis(T).unwrap();
    for (dt, want) in [(0, "live"), (301000, "stale"), (601000, "away")] {
        assert_eq!(status(&p, None, t + dt), want)
    }
}
#[test]
fn k209_machine_card() {
    assert_eq!(roundtrip(roster()[0].clone())["machine"]["id"], "desk");
}
#[test]
fn k210_pre_machine() {
    assert!(card(json!({"id":"old"})).unwrap().get("machine").is_none());
}
#[test]
fn k211_invalid_machine() {
    assert!(
        card(json!({"id":"old","machine":{"id":"-invalid"}}))
            .unwrap()
            .get("machine")
            .is_none()
    );
}
#[test]
fn k212_expansion() {
    assert_eq!(
        expand(&json!(["machine:desk"]), &roster()),
        ["machine:desk", "alice", "bob"]
    );
}
#[test]
fn k213_other_tokens() {
    assert_eq!(
        expand(&json!(["carl", "@room"]), &roster()),
        ["carl", "@room"]
    );
}
#[test]
fn k214_unique() {
    assert_eq!(
        expand(&json!(["alice", "machine:desk", "bob"]), &roster()),
        ["alice", "machine:desk", "bob"]
    );
}
#[test]
fn k215_unknown() {
    assert_eq!(
        expand(&json!(["machine:nowhere"]), &roster()),
        ["machine:nowhere"]
    );
}
#[test]
fn k262_keep_live() {
    let b = reconcile(&sessions(), &json!({"session":"b"}), LATER);
    assert_eq!(arr(&b["sessions"]).len(), 2);
    let a = reconcile(&b, &json!({"session":"a","status":"away"}), LATER);
    assert_eq!(a["status"], "live");
    assert_eq!(a["sessions"][0]["id"], "b");
    assert_eq!(
        reconcile(&a, &json!({"session":"b","status":"away"}), LATER),
        json!({"status":"away","sessions":[]})
    );
}
#[test]
fn k263_set() {
    assert_eq!(
        arr(&reconcile(&sessions(), &json!({"session":"a"}), T)["sessions"]).len(),
        1
    );
}
#[test]
fn k264_stable() {
    assert_eq!(
        reconcile(&sessions(), &json!({"session":"a"}), LATER),
        sessions()
    );
}
#[test]
fn k265_unnamed() {
    assert_eq!(
        reconcile(&sessions(), &json!({"status":"away"}), T),
        json!({"status":"away","sessions":[]})
    );
}
#[test]
fn k266_expire() {
    assert_eq!(reconcile(&stale(), &json!({"session":"a"}), T), sessions());
}
#[test]
fn k267_away() {
    assert_eq!(
        reconcile(&stale(), &json!({"session":"b","status":"away"}), T),
        json!({"status":"away","sessions":[]})
    );
}
#[test]
fn k268_bound() {
    let mut x = V::Null;
    for n in 0..50 {
        x = reconcile(&x, &json!({"session":n.to_string()}), T)
    }
    assert_eq!(arr(&x["sessions"]).len(), 32);
    assert_eq!(x["sessions"][0]["id"], "18");
    assert_eq!(x["sessions"][31]["id"], "49");
}
#[test]
fn k269_window() {
    let mut p = stale();
    p["sessions"]
        .as_array_mut()
        .unwrap()
        .push(sessions()["sessions"][0].clone());
    assert_eq!(
        reconcile(&p, &json!({"status":"live"}), T)["sessions"],
        sessions()["sessions"]
    );
}
#[test]
fn k270_session_roundtrip() {
    assert_eq!(
        roundtrip(json!({"id":"alice","presence":sessions()}))["presence"]["sessions"],
        sessions()["sessions"]
    );
}
#[test]
fn k271_no_sessions() {
    assert!(
        wire_card(json!({"id":"alice","presence":{"sessions":[]}}))["presence"]
            .get("sessions")
            .is_none()
    );
}
#[test]
fn k272_legacy() {
    let p = card(json!({"id":"alice","presence":{"last_seen":T,"status":"live"}})).unwrap();
    assert_eq!(p["presence"]["sessions"], json!([]));
    assert_eq!(status(&p["presence"], None, millis(T).unwrap()), "live");
}
#[test]
fn k273_malformed() {
    let p=card(json!({"id":"alice","presence":{"sessions":[{"id":"a","since":T},"oops",{},{"id":""},{"id":1}]}})).unwrap();
    assert_eq!(p["presence"]["sessions"], sessions()["sessions"]);
}
