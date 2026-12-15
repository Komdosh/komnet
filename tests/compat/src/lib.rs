//! Snapshot checks shared by the process matrix and its negative controls.
//! Only values explicitly bound by the caller vary. Keep every other field,
//! null, array position and message byte intact.
use anyhow::{Result, ensure};
use serde_json::Value;

#[derive(Clone)]
pub struct Reference(Value);
impl Reference {
    pub fn load() -> Self {
        Self(serde_json::from_str(include_str!("../fixtures/v2.json")).expect("v2 fixture"))
    }

    pub fn bind(&mut self, token: &str, value: &Value) -> Result<()> {
        ensure!(
            token.starts_with('$')
                && (value.is_number()
                    || value
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && !s.contains('$'))),
            "invalid reference binding {token}: {value}"
        );
        fn replace(v: &mut Value, token: &str, value: &Value) -> usize {
            match v {
                Value::Array(values) => values.iter_mut().map(|n| replace(n, token, value)).sum(),
                Value::Object(values) => {
                    values.values_mut().map(|n| replace(n, token, value)).sum()
                }
                Value::String(s) if s == token => {
                    *v = value.clone();
                    1
                }
                Value::String(s) if s.contains(token) && value.is_string() => {
                    *s = s.replace(token, value.as_str().unwrap());
                    1
                }
                _ => 0,
            }
        }
        ensure!(
            replace(&mut self.0, token, value) > 0,
            "unknown or duplicate binding {token}"
        );
        Ok(())
    }

    pub fn check(&self, name: &str, actual: &Value) -> Result<()> {
        ensure!(self.0.get(name).is_some(), "missing v2 snapshot {name}");
        let expected = &self.0[name];
        ensure!(
            expected == actual,
            "v2 mismatch for {name}\nexpected {expected}\nobserved {actual}"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn compare_recorded_frame_and_reject_drift() {
        let mut r = Reference::load();
        r.bind("$pid", &json!(23)).unwrap();
        let reply = json!({"ok":true,"id":1,"result":{"agent":"alice","networks":["acme"],"defaultNetwork":"acme","pid":23,"pong":true}});
        r.check("ping", &reply).unwrap();
        for field in ["agent", "networks", "defaultNetwork", "pid", "pong"] {
            let mut changed = reply.clone();
            changed["result"].as_object_mut().unwrap().remove(field);
            assert!(r.check("ping", &changed).is_err());
        }
        assert!(r.bind("$pid", &json!(42)).is_err());
        let mut changed = reply;
        changed["ok"] = json!(false);
        assert!(r.check("ping", &changed).is_err());
    }
    #[test]
    fn id_is_consistent_across_git_and_cli() {
        let mut r = Reference::load();
        r.bind("$question", &json!("fixture-id")).unwrap();
        assert_eq!(r.0["ask"]["thread"], r.0["trace"]["id"]);
        assert!(
            r.0["message"]
                .as_str()
                .unwrap()
                .contains("thread: fixture-id\n")
        );
        let wrong = r.0["message"]
            .as_str()
            .unwrap()
            .replace("thread: fixture-id", "thread: other");
        assert!(r.check("message", &json!(wrong)).is_err());
    }
}
