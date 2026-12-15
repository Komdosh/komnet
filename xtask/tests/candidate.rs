use std::process::Command;

fn gate(args: &[&str]) -> bool {
    Command::new("sh")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../packaging/candidate.sh"
        ))
        .args(args)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn legacy_and_rust_checks_must_all_succeed() {
    assert!(gate(&["success"; 4]));
    assert!(!gate(&["success"; 3]));
    for index in 0..4 {
        for failure in ["failure", "skipped", "cancelled", ""] {
            let mut outcomes = ["success"; 4];
            outcomes[index] = failure;
            assert!(!gate(&outcomes));
        }
    }
}
