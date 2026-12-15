//! Byte-level fixtures produced by the pre-migration codec. All keys are
//! disposable. Only the reference public key is part of the fixture.
use komnet_protocol::*;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

fn records() -> Value {
    let v: Value =
        serde_json::from_str(include_str!("../../../tests/compat/protocol/v2.fixture")).unwrap();
    assert_eq!(v["reference"], "9777e30471413235f4e1c09dad0b36772ddedaf8");
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(
        cases
            .iter()
            .map(|row| row["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "basic", "scalars", "blocks", "review", "task", "claim", "folded"
        ]
    );
    v
}

fn ssh(directory: &Path) -> Command {
    let mut cmd = Command::new("ssh-keygen");
    cmd.current_dir(directory)
        .env("HOME", directory)
        .env_remove("SSH_AUTH_SOCK")
        .stdin(Stdio::null());
    cmd
}

fn verify(directory: &Path, allowed: &str, sig: &str, payload: &str) -> bool {
    let output = ssh(directory)
        .args([
            "-Y", "verify", "-f", allowed, "-I", "writer", "-n", "komnet", "-s", sig,
        ])
        .stdin(fs::File::open(directory.join(payload)).unwrap())
        .output()
        .unwrap();
    output.status.success()
}

#[test]
fn reference_bytes() {
    let v = records();
    for row in v["cases"].as_array().unwrap() {
        let m = parse_message(row["input"].as_str().unwrap()).unwrap();
        assert_eq!(
            serialize_message(&m).unwrap(),
            row["bytes"],
            "wire for {}",
            row["name"]
        );
        assert_eq!(
            canonical_form(&m).unwrap(),
            row["canonical"],
            "canonical for {}",
            row["name"]
        );
    }
}

#[test]
fn ssh_cross_signatures() {
    let v = records();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let key = ssh(dir)
        .args([
            "-q", "-t", "ed25519", "-C", "fixture", "-N", "", "-f", "key",
        ])
        .output()
        .unwrap();
    assert!(
        key.status.success(),
        "{}",
        String::from_utf8_lossy(&key.stderr)
    );
    fs::write(
        dir.join("allowed"),
        format!(
            "writer {}",
            fs::read_to_string(dir.join("key.pub")).unwrap()
        ),
    )
    .unwrap();
    fs::write(
        dir.join("reference.allowed"),
        v["allowed"].as_str().unwrap(),
    )
    .unwrap();
    for row in v["cases"].as_array().unwrap() {
        let m = parse_message(row["input"].as_str().unwrap()).unwrap();
        let body = canonical_form(&m).unwrap();
        fs::write(
            dir.join("reference.sig"),
            format!("{}\n", m["header"]["sig"].as_str().unwrap()),
        )
        .unwrap();
        fs::write(dir.join("reference"), row["canonical"].as_str().unwrap()).unwrap();
        fs::write(dir.join("native"), &body).unwrap();
        assert!(
            verify(dir, "reference.allowed", "reference.sig", "native"),
            "reference → Rust {}",
            row["name"]
        );
        let sign = ssh(dir)
            .args(["-Y", "sign", "-f", "key", "-n", "komnet", "native"])
            .output()
            .unwrap();
        assert!(
            sign.status.success(),
            "{}",
            String::from_utf8_lossy(&sign.stderr)
        );
        assert!(
            verify(dir, "allowed", "native.sig", "reference"),
            "Rust → reference bytes {}",
            row["name"]
        );
        fs::write(dir.join("native"), format!("{body}\n")).unwrap();
        assert!(!verify(dir, "reference.allowed", "reference.sig", "native"));
        fs::remove_file(dir.join("native.sig")).unwrap();
    }
}

#[test]
fn body_verbatim_and_optional_fields() {
    let raw = records()["cases"][0]["input"].as_str().unwrap().to_string();
    for body in ["", "without LF", "with LF\n", "two\n\n"] {
        let mut m = parse_message(&raw).unwrap();
        m["body"] = json!(body);
        let canonical = canonical_form(&m).unwrap();
        assert_eq!(canonical.split_once("\n\n").unwrap().1, body);
        let persisted = serialize_message(&m).unwrap();
        let expected = if body.ends_with('\n') {
            body.to_string()
        } else {
            format!("{body}\n")
        };
        assert_eq!(parse_message(&persisted).unwrap()["body"], expected);
    }
    let raw=raw.replace("priority: normal","priority: null\nmentions: null\nrefs: []\nx-blank: null\nx-collection: []\nunsafe_reason: ''");
    let m = parse_message(&raw).unwrap();
    assert_eq!(m["header"]["priority"], "normal");
    assert_eq!(m["header"]["mentions"], json!([]));
    assert!(m["header"].get("unsafeReason").is_none());
    assert_eq!(
        m["header"]["extra"],
        json!({"x-blank":null,"x-collection":[]})
    );
}
#[test]
fn snapshots_validate_machine_and_lease() {
    let id = ulid();
    let root = create_task(&json!({"id":id,"creator":"a","title":"Ship","target":"machine:desk"}))
        .unwrap();
    let mut claim = root.clone();
    claim["assignee"] = json!("b");
    claim["state"] = json!("claimed");
    claim["action"] = json!("claimed");
    assert!(parse_task(&task_to_wire(&claim)).is_err());
    claim["assigneeMachine"] = json!("desk");
    assert_eq!(
        parse_task(&task_to_wire(&claim)).unwrap(),
        Some(claim.clone())
    );
    assert_task_transition(&root, &claim, "b").unwrap();
    for ttl in [29, 30, 86400, 86401] {
        let lease =
            create_claim(&json!({"id":id,"resource":"Build:all","holder":"a","ttlSeconds":ttl}));
        assert_eq!(lease.is_ok(), (30..=86400).contains(&ttl));
    }
}
