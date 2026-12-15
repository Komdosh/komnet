use super::*;
fn header() -> V {
    json!({"from":"alice","mentions":["machine:desk"],"needs":"agent"})
}
#[test]
fn k175_human() {
    let mut h = json!({"from":"alice","needs":"human","mentions":["bob"]});
    assert!(deliver(&h, "bob", None));
    assert!(!deliver(&h, "carol", None));
    h["mentions"] = json!([]);
    assert!(deliver(&h, "carol", None));
    assert!(!deliver(&h, "alice", None))
}
#[test]
fn k216_whole_machine() {
    for id in ["bob", "carol"] {
        assert!(deliver(&header(), id, Some("desk")));
    }
}
#[test]
fn k217_other_machine() {
    assert!(!deliver(&header(), "bob", Some("other")));
}
#[test]
fn k218_no_self() {
    assert!(!deliver(&header(), "alice", Some("desk")));
}
#[test]
fn k219_no_machine() {
    assert!(!deliver(&header(), "bob", None));
}
#[test]
fn k294_bounded() {
    for (given, want) in [(-1, 1000), (0, 1000), (3210, 3210), (900000, 60000)] {
        assert_eq!(wait_timeout(&json!({"timeoutMs":given})), want);
    }
    assert_eq!(wait_timeout(&V::Null), 30000);
}
