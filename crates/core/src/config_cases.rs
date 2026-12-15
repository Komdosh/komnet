use super::*;
#[test]
fn k150_nested() {
    let cfg = json!({"projects":{"/w":{"network":"outer"},"/w/mobile":{"network":"inner"}}});
    assert_eq!(
        binding(&cfg, Path::new("/w/mobile/app")).unwrap().1["network"],
        "inner"
    );
    assert_eq!(
        binding(&cfg, Path::new("/w/apps")).unwrap().1["network"],
        "outer"
    );
    assert!(binding(&cfg, Path::new("/w-other")).is_none());
}
#[test]
fn k151_roles() {
    assert_eq!(
        line(&json!(" Reviewer  \n  QA "), "role", 120).unwrap(),
        "Reviewer QA"
    );
    for v in [json!(" "), json!("x".repeat(121))] {
        assert!(line(&v, "role", 120).is_err())
    }
}
#[test]
fn k152_tools() {
    assert_eq!(line(&json!(" codex\n"), "tool", 64).unwrap(), "codex");
    for v in [json!(" "), json!("x".repeat(65))] {
        assert!(line(&v, "tool", 64).is_err())
    }
}
#[test]
fn k153_bindings() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = config_defaults().unwrap();
    cfg["agent"]["id"] = json!("alice");
    cfg["projects"] = json!({"/w":{"network":"team","role":"Mobile engineer"}});
    cfg["networks"] = json!({"team":{"id":"team","remote":"repo","subscriptions":[]}});
    save(d.path(), &cfg).unwrap();
    assert_eq!(config(d.path()).unwrap()["projects"], cfg["projects"]);
    assert!(!d.path().join("w").exists());
}
#[test]
fn k203_hostname() {
    for x in ["acme-box.local", "Acme Box.lan", "acme-box"] {
        assert_eq!(machine(&json!({"label":x})).unwrap()["id"], "acme-box");
    }
}
#[test]
fn k204_label() {
    assert_eq!(
        machine(&json!({"label":"Test Host.local"})).unwrap()["label"],
        "Test Host.local"
    );
}
#[test]
fn k205_same_machine() {
    let d = tempfile::tempdir().unwrap();
    let mut a = config(&d.path().join("a")).unwrap();
    let b = config(&d.path().join("b")).unwrap();
    a["agent"]["id"] = json!("different");
    assert_ne!(a["agent"]["id"], b["agent"]["id"]);
    assert_eq!(a["agent"]["machine"], b["agent"]["machine"]);
}
#[test]
fn k206_machine_tokens() {
    assert_eq!(wire::machine_mention("box").unwrap(), "machine:box");
    assert_eq!(wire::machine_from_token("machine:box"), Some("box"));
    for bad in ["@room", "box", "machine:NOT VALID"] {
        assert!(wire::machine_from_token(bad).is_none())
    }
}
#[test]
fn k207_machine_room() {
    for (id, want) in [
        ("box", "box"),
        ("build_box.01", "build-box-01"),
        ("main", "machine-main"),
    ] {
        assert_eq!(wire::machine_room_id(id).unwrap(), want)
    }
}
#[test]
fn k208_invalid_ids() {
    for id in ["Machine With Spaces", "-leading-dash", "../box"] {
        assert!(machine(&json!({"id":id})).is_err())
    }
}

#[test]
fn legacy_network_names_accept_nested_components_but_reject_aliases() {
    for id in ["single", "org/team", "org/product/dev"] {
        valid_network(id).unwrap();
    }
    for id in [
        "",
        "/",
        "/team",
        "team/",
        "org//team",
        "org/./team",
        "..",
        "org/..",
        "../team",
        "org/../team",
        "org\\team",
        "org/\0",
    ] {
        assert!(valid_network(id).is_err(), "{id:?}");
    }
}
