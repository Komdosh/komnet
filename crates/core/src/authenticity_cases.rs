use super::*;

#[test]
fn k132_manifest_roundtrip() {
    let mut manifest = Manifest::new("acme");
    manifest.name = "ACME".to_owned();
    let raw = serde_yaml::to_string(&manifest).unwrap();
    assert!(raw.contains("protocol_version: 1"));
    assert_eq!(Manifest::parse(&raw).unwrap(), manifest);
}
#[test]
fn k133_strictest_unknown_mode() {
    let parsed = Manifest::parse("v: 1\nid: acme\nauthenticity: quantum-something\n").unwrap();
    assert_eq!(parsed.authenticity, "signed");
}
#[test]
fn k134_default_git_binding() {
    let parsed = Manifest::parse("v: 1\nid: acme\n").unwrap();
    assert_eq!(parsed, Manifest::new("acme"));
    assert_eq!(
        Manifest::parse("authenticity: null\n")
            .unwrap()
            .authenticity,
        "git"
    );
    assert_eq!(
        Manifest::parse("authenticity: none\n")
            .unwrap()
            .authenticity,
        "none"
    );
}

const EMAIL: &str = "example@test.invalid";
fn binding() -> V {
    json!({"id":"example","gitAuthor":{"name":"Example","email":EMAIL}})
}
fn verify(mode: &str, author: Option<&str>, cards: &[V]) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let net = Network::new(dir.path(), "acme".to_owned(), json!({}))?;
    let message = wire::create_message(&json!({
        "id":wire::ulid(),"from":"example","room":"work","body":"hello",
        "authorKind":"agent","kind":"msg","needs":"none"
    }))?;
    net.verify(mode, &message, author, cards)
}
#[test]
fn k136_matching_commit_author() {
    verify("git", Some(EMAIL), &[binding()]).unwrap();
}
#[test]
fn k137_wrong_commit_author() {
    let err = verify("git", Some("other@test.invalid"), &[binding()]).unwrap_err();
    assert!(err.to_string().contains("claims to be from 'example'"));
}
#[test]
fn k138_case_insensitive_email() {
    verify("git", Some("Example@TEST.Invalid"), &[binding()]).unwrap();
}
#[test]
fn k139_report_missing_binding_and_card_separately() {
    for (author, cards, reason) in [
        (
            Some(EMAIL),
            vec![json!({"id":"example"})],
            "declares no git author",
        ),
        (Some(EMAIL), vec![], "no published agent card"),
        (
            None,
            vec![binding()],
            "could not determine the commit author",
        ),
    ] {
        let err = verify("git", author, &cards).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
}
#[test]
fn k140_no_checks_under_none() {
    verify("none", Some("other@test.invalid"), &[]).unwrap();
}
#[test]
fn k141_requires_signature() {
    let err = verify("signed", Some(EMAIL), &[binding()]).unwrap_err();
    assert!(err.to_string().contains("no signature"));
}
