mod common;
use common::Test;
use komnet_daemon::{Backend, Connection, Method};
use serde_json::json;

#[test]
fn k352_long_lived_backend_reloads_subscriptions() {
    let t = Test::new();
    if std::env::var_os("KOMNET_CONFIG_RELOAD_CHILD").is_none() {
        let output = t
            .process(std::env::current_exe().unwrap().to_str().unwrap())
            .env("KOMNET_CONFIG_RELOAD_CHILD", "1")
            .args([
                "--exact",
                "k352_long_lived_backend_reloads_subscriptions",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(common::checked(output, 0).contains("1 passed"));
        return;
    }
    t.init("author");
    t.run("author", &["room", "create", "work"]);
    let mut backend = Connection::open(&t.home("author"), None, true, false, None).unwrap();
    assert_eq!(backend.mode(), "direct");
    let read = json!({"room":"new-room"});
    let err = backend.call(Method::Read, read.clone(), None).unwrap_err();
    assert_eq!(komnet_daemon::error_code(&err), "NOT_SUBSCRIBED");
    t.run("author", &["room", "create", "new-room"]);
    assert_eq!(backend.call(Method::Read, read, None).unwrap(), json!([]));
}
