//! Synchronous @komnet/protocol exports. The JS boundary converts Date, Set,
//! Map and undefined. All validation and wire operations use komnet-protocol.
use anyhow::{Context, Result, bail, ensure};
use komnet_protocol as wire;
use serde_json::{Value as V, json};

fn string(v: &V) -> &str {
    v.as_str().unwrap_or_default()
}

fn with_source<T>(result: Result<T>, source: &V) -> Result<T> {
    result.map_err(|mut error| {
        if let Some(e) = error.downcast_mut::<wire::ProtocolError>()
            && e.code == "MALFORMED_MESSAGE"
        {
            e.source = source.as_str().map(str::to_owned);
        }
        error
    })
}

// Return indices so callers receive the exact same JS objects, including
// any non-serializable metadata attached by a consumer.
fn order(rows: &V, grouped: bool) -> Result<V> {
    let rows: Vec<_> = rows
        .as_array()
        .context("expected an array of messages")?
        .iter()
        .enumerate()
        .map(|(index, header)| json!({"index":index,"header":header}))
        .collect();
    if grouped {
        let groups: Vec<_> = wire::group_by_thread(&rows)
            .into_iter()
            .map(|(id, group)| {
                let ids: Vec<_> = group
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| &m["index"])
                    .collect();
                json!([id, ids])
            })
            .collect();
        Ok(V::Array(groups))
    } else {
        Ok(V::Array(
            wire::thread_order(&rows)
                .into_iter()
                .map(|mut m| m["index"].take())
                .collect(),
        ))
    }
}

pub fn invoke(name: &str, args: &[V]) -> Result<V> {
    let arg = |i: usize| args.get(i).unwrap_or(&V::Null);
    let (a, b, c) = (arg(0), arg(1), arg(2));
    let (x, y, z) = (string(a), string(b), string(c));
    Ok(match name {
        "isSupportedVersion" => json!(a.as_i64().is_some_and(wire::is_supported_version)),
        "createReviewTask" => wire::create_review_task(a)?,
        "parseReviewTask" => json!(with_source(wire::parse_review_task(a), b)?),
        "reviewTaskToWire" => wire::review_task_to_wire(a),
        "isReviewWireKey" => json!(wire::is_review_wire_key(x)),
        "isReviewTaskState" => json!(wire::is_review_task_state(x)),
        "isCanonicalRepositoryId" => json!(wire::is_canonical_repository_id(x)),
        "isTerminalReviewTaskState" => json!(wire::is_terminal_review_task_state(x)),
        "assertCanonicalRepositoryId" => json!(wire::assert_canonical_repository_id(x)?),
        "assertInitialReviewTask" => {
            wire::assert_initial_review_task(a, y)?;
            V::Null
        }
        "assertReviewTransition" => {
            wire::assert_review_transition(a, b, z)?;
            V::Null
        }
        "createTask" => wire::create_task(a)?,
        "parseTask" => json!(with_source(wire::parse_task(a), b)?),
        "taskToWire" => wire::task_to_wire(a),
        "isTaskWireKey" => json!(wire::is_task_wire_key(x)),
        "isTaskState" => json!(wire::is_task_state(x)),
        "isTaskAction" => json!(wire::is_task_action(x)),
        "isTaskUpdateAction" => json!(wire::is_task_update_action(x)),
        "isTaskTarget" => json!(wire::is_task_target(x)),
        "isTerminalTaskState" => json!(wire::is_terminal_task_state(x)),
        "taskTargetMachine" => json!(wire::task_target_machine(a.as_str())),
        "assertInitialTask" => {
            wire::assert_initial_task(a, y)?;
            V::Null
        }
        "assertTaskTransition" => {
            wire::assert_task_transition(a, b, z)?;
            V::Null
        }
        "ulid" if args.is_empty() => json!(wire::ulid()),
        "ulid" => {
            let time = a.as_f64().unwrap_or(f64::NAN).floor();
            ensure!(
                (0.0..=wire::MAX_ULID_TIME as f64).contains(&time),
                "ulid: timestamp {} out of range",
                if a.is_null() {
                    "NaN".to_owned()
                } else {
                    a.to_string()
                }
            );
            json!(wire::ulid_at(time as u64)?)
        }
        "isUlid" => json!(wire::is_ulid(x)),
        "ulidTime" => json!(wire::ulid_time(x)?),
        "compareUlid" => json!(wire::compare_ulid(x, y) as i8),
        "isRoomId" => json!(wire::is_room_id(x)),
        "isAgentId" => json!(wire::is_agent_id(x)),
        "isMachineId" => json!(wire::is_machine_id(x)),
        "isMachineToken" => json!(wire::is_machine_token(x)),
        "assertRoomId" => json!(wire::assert_room_id(x)?),
        "assertAgentId" => json!(wire::assert_agent_id(x)?),
        "assertMachineId" => json!(wire::assert_machine_id(x)?),
        "machineMention" => json!(wire::machine_mention(x)?),
        "machineFromToken" => json!(wire::machine_from_token(x)),
        "machineRoomId" => json!(wire::machine_room_id(x)?),
        "slugify" => json!(wire::slugify(x, b.as_u64().unwrap_or(63) as usize)),
        "splitFrontmatter" => {
            let (frontmatter, body) = with_source(wire::split_frontmatter(x), b)?;
            json!({"frontmatter":frontmatter,"body":body})
        }
        "parseMessage" => with_source(wire::parse_message(x), b)?,
        "serializeMessage" => json!(wire::serialize_message(a)?),
        "canonicalForm" => json!(wire::canonical_form(a)?),
        "createMessage" => wire::create_message(a)?,
        "isThreadRoot" => json!(wire::is_thread_root(a)),
        "isAddressedTo" => {
            let subscribed = c.as_array().is_some_and(|rooms| rooms.contains(&a["room"]));
            let machine = arg(3).as_str();
            if let Some(id) = machine
                && a["from"] != y
                && !a["mentions"].as_array().is_some_and(|ms| ms.contains(b))
            {
                wire::assert_machine_id(id)?;
            }
            json!(wire::is_addressed_to(a, y, subscribed, machine))
        }
        "roomRef" => json!(wire::room_ref(x)?),
        "roomIdFromRef" => json!(wire::room_id_from_ref(x)),
        "roomDir" => json!(wire::room_dir(x)?),
        "roomConfigPath" => json!(wire::room_config_path(x)?),
        "messageDir" => json!(wire::message_dir(x, y.parse()?)?),
        "messagePath" => json!(wire::message_path(a)?),
        "messageFilename" => json!(wire::message_filename(a)?),
        "compactTimestamp" => json!(wire::compact_timestamp(x.parse()?)),
        "parseMessagePath" => json!(wire::parse_message_path(x)),
        "isMessagePath" => json!(wire::is_message_path(x)),
        "digestPath" => json!(wire::digest_path(x, y, c.as_str())?),
        "decisionPath" => json!(wire::decision_path(
            x,
            b.as_u64().with_context(|| format!(
                "decision sequence must be a positive integer, got {b}"
            ))?,
            z
        )?),
        "receiptPath" => json!(wire::receipt_path(x, y)?),
        "agentCardPath" => json!(wire::agent_card_path(x)?),
        "agentProfilePath" => json!(wire::agent_profile_path(x)?),
        "sealLockPath" => json!(wire::seal_lock_path(x)?),
        "sealTransactionPath" => json!(wire::seal_transaction_path(x)?),
        "mayModify" => json!(wire::may_modify(x, y)),
        "compareMessages" => json!(wire::compare_messages(a, b) as i8),
        "threadOrder" => order(a, false)?,
        "groupByThread" => order(a, true)?,
        "claimToWire" => wire::claim_to_wire(a),
        "createClaim" => wire::create_claim(a)?,
        "isClaimAction" => json!(wire::is_claim_action(x)),
        "isResourceName" => json!(wire::is_resource_name(x)),
        "parseClaim" => json!(with_source(wire::parse_claim(a), b)?),
        _ => bail!("unknown protocol export {name}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_error_metadata() {
        let mut err =
            invoke("parseTask", &[json!({"task_id":"bad"}), json!("sample.md")]).unwrap_err();
        let data = err.downcast_mut::<wire::ProtocolError>().unwrap();
        assert_eq!(data.code, "MALFORMED_MESSAGE");
        assert_eq!(data.source.as_deref(), Some("sample.md"));
        let err = invoke(
            "parseMessage",
            &[json!("---\nv: 7\n---\n"), json!("newer.md")],
        )
        .unwrap_err();
        let data = err.downcast_ref::<wire::ProtocolError>().unwrap();
        assert_eq!(data.version, Some(7));
        assert_eq!(data.source, None);
    }
    #[test]
    fn order_preserves_callers_objects() {
        let headers = json!([{"id":"a","thread":"b","inReplyTo":"b"},{"id":"b","thread":"b"},{"id":"c","thread":"c"}]);
        assert_eq!(
            invoke("threadOrder", std::slice::from_ref(&headers)).unwrap(),
            json!([1, 0, 2])
        );
        assert_eq!(
            invoke("groupByThread", &[headers]).unwrap(),
            json!([["b", [1, 0]], ["c", [2]]])
        );
    }
}
