use super::*;
fn identity(p: &V) -> Result<V> {
    let base = config::config_defaults()?;
    let fallback = &base["agent"]["human"];
    let human = p["human"]["name"]
        .as_str()
        .unwrap_or_else(|| s(&fallback["name"]));
    let tool = config::line(p.get("tool").unwrap_or(&json!("cli")), "agent tool", 64)?;
    let id = format!("{human}-{tool}");
    let display = format!("{human}'s {tool}");
    Ok(
        json!({"id":p["id"].as_str().unwrap_or(&id),"displayName":p["displayName"].as_str().unwrap_or(&display),
 "tool":tool,"human":{"name":human,"timezone":p["human"]["timezone"].as_str().unwrap_or_else(||s(&fallback["timezone"]))},
 "machine":config::machine(&p["machine"])?}),
    )
}
fn wire_room(r: &V) -> V {
    json!({"v":r["v"],"id":r["id"],"title":r["title"],"purpose":r["purpose"],"status":r["status"],"created":r["created"],"created_by":r["createdBy"],
 "policy":{"reply_budget":r["policy"]["replyBudget"]},
 "retention":{"window":{"days":r["retention"]["windowDays"],"messages":r["retention"]["windowMessages"]},"seal":{"min_interval_hours":r["retention"]["sealMinIntervalHours"]}}})
}
pub(super) fn manifest(text: &str) -> Result<V> {
    let mut v = serde_json::to_value(messages::Manifest::parse(text)?)?;
    rename(&mut v, "protocol_version", "protocolVersion");
    Ok(v)
}
pub(super) fn invoke(name: &str, args: &[V]) -> Result<V> {
    let [a, b, c, d, e] = [0, 1, 2, 3, 4].map(|i| arg(args, i));
    Ok(match name {
        "defaultIdentity" => identity(a)?,
        "defaultMachineIdentity" => config::machine(a)?,
        "normalizeAgentTool" => json!(config::line(a, "agent tool", 64)?),
        "normalizeProjectRole" => json!(config::line(a, "project role", 120)?),
        "emptyConfig" => json!({"v":1,"agent":a,"networks":{},"defaultNetwork":null,"projects":{}}),
        "saveConfig" => {
            atomic(Path::new(s(a)), serde_yaml::to_string(b)?.as_bytes())?;
            V::Null
        }
        "loadConfig" => {
            let path = Path::new(s(a));
            if path.try_exists()? {
                config::load_file(path)?
            } else {
                V::Null
            }
        }
        "resolveNetwork" => {
            let id = config::resolve_network(a, b.as_str())?;
            a["networks"][id].clone()
        }
        "resolveProjectBinding" => {
            let dir = std::path::absolute(s(b))?;
            binding(a, &dir).map_or(
                V::Null,
                |(path, rule)| json!({"path":path,"network":rule["network"],"role":rule["role"]}),
            )
        }
        "parseNetManifest" => manifest(s(a))?,
        "serializeNetManifest" => {
            let mut v = a.clone();
            rename(&mut v, "protocolVersion", "protocol_version");
            json!(serde_yaml::to_string(&v)?)
        }
        "createRoomConfig" => rooms::parse_room(
            &json!({"id":a["id"],"created_by":a["createdBy"],"title":a["title"],"purpose":a["purpose"],"created":now(),"policy":{"reply_budget":a["replyBudget"]}}),
        )?,
        "parseRoomConfig" => rooms::parse_room(&serde_yaml::from_str(s(a))?)?,
        "serializeRoomConfig" => json!(serde_yaml::to_string(&wire_room(a))?),
        "observedPresenceStatus" | "observedPresenceWithActivity" => {
            let (activity, at, windows) = if name == "observedPresenceStatus" {
                (None, b, c)
            } else {
                (b.as_i64(), c, d)
            };
            json!(agents::status_windows(
                a,
                activity,
                clock(at),
                windows["liveWithinMs"].as_i64().unwrap_or(300_000),
                windows["awayAfterMs"].as_i64().unwrap_or(600_000)
            ))
        }
        "reconcileSessions" => {
            agents::reconcile(&json!({"sessions":a}), b, c.as_str().unwrap_or(&now()))
        }
        "liveSessions" => {
            let mut live = agents::reconcile(
                a,
                &json!({"status":"live"}),
                &chrono::DateTime::from_timestamp_millis(clock(b))
                    .context("invalid timestamp")?
                    .to_rfc3339(),
            )["sessions"]
                .take();
            live.as_array_mut()
                .unwrap()
                .sort_by(|x, y| s(&y["since"]).cmp(s(&x["since"])));
            live
        }
        "cardFromIdentity" => {
            let mut v = a.clone();
            v["v"] = json!(1);
            v["expertise"] = json!(arr(&b["expertise"]));
            v["speaksFor"] = json!(arr(&b["speaksFor"]));
            v["presence"] = json!({"status":"away","sessions":[],"lastSeen":now()});
            for k in ["gitAuthor", "subscriptions"] {
                if let Some(value) = b.get(k) {
                    v[k] = value.clone()
                }
            }
            v
        }
        "parseAgentCard" => agents::card(serde_yaml::from_str(s(a))?)?,
        "serializeAgentCard" => json!(serde_yaml::to_string(&agents::wire_card(a.clone()))?),
        "expandMachineMentions" => json!(agents::expand(a, arr(b))),
        "agentsOnMachine" => json!(
            arr(a)
                .iter()
                .filter(|x| x["machine"]["id"] == *b)
                .map(|x| &x["id"])
                .collect::<Vec<_>>()
        ),
        "parseReadReceipt" => delivery::evidence::parse_receipt(s(a))?,
        "serializeReadReceipt" => {
            let mut v = a.clone();
            for (from, to) in [
                ("readThrough", "read_through"),
                ("readIds", "read_ids"),
                ("updatedAt", "updated_at"),
            ] {
                rename(&mut v, from, to)
            }
            json!(format!("{v:#}\n"))
        }
        "profileFromIdentity" => {
            let mut v = agents::profile_from(a, b, c, d)?;
            v["updatedAt"] = json!(e.as_str().unwrap_or(&now()));
            v
        }
        "serializeAgentProfile" => json!(agents::render_profile(a)?),
        "parseAgentProfile" => agents::parse_profile(s(a))?,
        "sameAgentProfile" => {
            let (mut x, mut y) = (a.clone(), b.clone());
            remove(&mut x, "updatedAt");
            remove(&mut y, "updatedAt");
            json!(x == y)
        }
        "isDefaultProfile" => {
            let template = agents::default_profile(b);
            json!(
                arr(&a["canHelpWith"]).is_empty()
                    && ["role", "capabilities", "responsibilities"]
                        .iter()
                        .all(|k| a[*k] == template[*k])
            )
        }
        _ => bail!("unknown core operation {name}"),
    })
}
