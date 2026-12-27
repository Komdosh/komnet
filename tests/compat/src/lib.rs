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

    /// Keep the pinned frames intact except for the approved discovery additions.
    pub fn candidate_mcp() -> Self {
        let mut reference = Self::load();
        reference.0["initialize"]["result"]["instructions"] =
            include_str!("../../../crates/mcp/src/instructions.txt").into();
        let schema: Value =
            serde_json::from_str(include_str!("../../../crates/mcp/src/tools.json"))
                .expect("candidate MCP schema");
        let tools = &mut reference.0["tools/list"]["result"]["tools"];
        for (index, selector, view) in [
            (0, "scope", "waiting"),
            (5, "view", "who"),
            (6, "view", "stats"),
        ] {
            let tool = &mut tools[index];
            let current = &schema["tools"][index];
            tool["description"] = current["description"].clone();
            let props = &mut tool["inputSchema"]["properties"];
            let added = &current["inputSchema"]["properties"];
            props[selector]["enum"]
                .as_array_mut()
                .unwrap()
                .push(view.into());
            match view {
                "waiting" => props["limit"]["description"] = added["limit"]["description"].clone(),
                "who" => props["query"] = added["query"].clone(),
                "stats" => props["since"] = added["since"].clone(),
                _ => unreachable!(),
            }
        }
        reference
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
        let text = value.as_str().unwrap_or_default();
        match token {
            "$question" | "$reply" => ensure!(
                text.len() == 26
                    && text.as_bytes()[0] <= b'7'
                    && text
                        .bytes()
                        .all(|c| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&c)),
                "invalid ULID"
            ),
            "$sent" | "$answered" | "$viewed" => {
                let ts = chrono::DateTime::parse_from_rfc3339(text)?;
                ensure!(
                    ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true) == text,
                    "noncanonical timestamp"
                );
            }
            "$seen" => ensure!(
                matches!(text.len(), 40 | 64)
                    && text
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "invalid Git object ID"
            ),
            "$pid" => ensure!(value.as_u64().is_some_and(|n| n > 0), "invalid PID"),
            _ => {}
        }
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
    fn discovery_keeps_old_tools_strict_and_requires_new_views() {
        let old = Reference::load();
        let new = Reference::candidate_mcp();
        let frame = &new.0["tools/list"];
        assert!(old.check("tools/list", frame).is_err());
        assert!(new.check("tools/list", &old.0["tools/list"]).is_err());
        let mut changed = frame.clone();
        changed["result"]["tools"][0]["inputSchema"]["properties"]["limit"]["maximum"] = json!(999);
        assert!(new.check("tools/list", &changed).is_err());
    }
    #[test]
    fn id_is_consistent_across_git_and_cli() {
        let mut r = Reference::load();
        assert!(r.bind("$question", &json!("fixture-id")).is_err());
        assert!(r.bind("$sent", &json!("2026-02-29T04:05:06.000Z")).is_err());
        r.bind("$question", &json!("01ARZ3NDEKTSV4RRFFQ69G5FAV"))
            .unwrap();
        assert_eq!(r.0["ask"]["thread"], r.0["trace"]["id"]);
        assert!(
            r.0["message"]
                .as_str()
                .unwrap()
                .contains("thread: 01ARZ3NDEKTSV4RRFFQ69G5FAV\n")
        );
        let wrong = r.0["message"]
            .as_str()
            .unwrap()
            .replace("thread: 01ARZ3NDEKTSV4RRFFQ69G5FAV", "thread: other");
        assert!(r.check("message", &json!(wrong)).is_err());
    }
}
