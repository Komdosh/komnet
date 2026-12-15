use super::reduce::{groups, iso_time};
use super::*;

pub fn reduce_claims(messages: &[V], now: i64) -> Vec<V> {
    let mut results = Vec::new();
    for events in groups(messages, "claim", "resource") {
        let mut holder: Option<&V> = None;
        let mut expires = 0;
        let mut contenders = Vec::new();
        for m in events {
            let h = &m["header"];
            let c = &h["claim"];
            let Some(at) = millis(s(&h["ts"])) else {
                continue;
            };
            let owns = holder.is_some_and(|prev| prev["header"]["claim"]["holder"] == c["holder"]);
            if c["action"] == "released" {
                if owns {
                    holder = None
                }
                continue;
            }
            if holder.is_some() && at < expires && !owns {
                if !contenders.contains(&&c["holder"]) {
                    contenders.push(&c["holder"])
                }
                continue;
            }
            let Some(ttl) = c["ttlSeconds"]
                .as_i64()
                .filter(|t| (30..=86400).contains(t))
            else {
                continue;
            };
            expires = at + ttl * 1000;
            holder = Some(m);
            contenders.clear();
        }
        let Some(m) = holder else { continue };
        let h = &m["header"];
        let expired = now >= expires;
        if expired {
            contenders.clear()
        }
        results.push(json!({
            "resource":h["claim"]["resource"],"holder":h["claim"]["holder"],"since":h["ts"],
            "expiresAt":iso_time(expires),"expired":expired,"note":s(&m["body"]).trim(),
            "messageId":h["id"],"contenders":contenders
        }));
    }
    results.sort_by_cached_key(|row| s(&row["resource"]).to_ascii_lowercase());
    results
}

pub fn current_holder<'a>(statuses: &'a [V], resource: &str) -> Option<&'a V> {
    statuses
        .iter()
        .find(|row| row["resource"] == resource && row["expired"] == false)
}

impl Network {
    fn claim_list(&self, room: &str, sync: bool) -> Result<Vec<V>> {
        self.require(room, "list claims in")?;
        if sync {
            let _ = self.sync();
        }
        Ok(reduce_claims(
            &self.live(room)?,
            Utc::now().timestamp_millis(),
        ))
    }

    pub(super) fn claims(&self, method: &str, room: &str, p: &V) -> Result<V> {
        if method == "claims" {
            return Ok(V::Array(self.claim_list(room, true)?));
        }
        let resource = s(&p["resource"]);
        let release = method == "claimRelease";
        if release {
            self.require(room, "release a resource in")?;
        } else {
            self.require(room, "claim a resource in")?;
            ensure!(
                wire::is_resource_name(resource),
                "not a usable resource name: {resource:?} — use [a-z0-9._:/-], e.g. core/social/graph"
            );
        }
        let statuses = self.claim_list(room, !release)?;
        let held = current_holder(&statuses, resource);
        if release && !held.is_some_and(|status| status["holder"] == self.agent()) {
            return Ok(json!({"released":false}));
        }
        if !release && held.is_some_and(|status| status["holder"] != self.agent()) {
            return Ok(json!({"granted":false,"status":held}));
        }
        let mut input = json!({"id":wire::ulid(),"resource":resource,"holder":self.agent()});
        let note = if release {
            input["action"] = json!("released");
            format!("released {resource}")
        } else {
            input["ttlSeconds"] = p["ttlSeconds"].clone();
            format!("holding {resource}")
        };
        let claim = wire::create_claim(&input)?;
        self.send(
            room,
            &json!({
                "body":p["note"].as_str().unwrap_or(&note),"kind":"status","needs":"none",
                "tags":["claim",format!("claim:{resource}")],"claim":claim
            }),
            false,
        )?;
        if release {
            return Ok(json!({"released":true}));
        }
        // A simultaneous writer may have won the race during the push.
        let refreshed = self.claim_list(room, true)?;
        let after = current_holder(&refreshed, resource);
        Ok(json!({"granted":after.is_some_and(|row|row["holder"]==self.agent()),"status":after}))
    }
}
