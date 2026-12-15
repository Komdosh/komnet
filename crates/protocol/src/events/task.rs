use super::{bounded, copy_optional, event_id, has_fields, transition};
use crate::{choice, is_machine_token, machine_from_token, malformed, required, valid_agent};
use anyhow::Result;
use serde_json::{Value, json};

pub const TASK_STATES: &[&str] = &[
    "open",
    "claimed",
    "in_progress",
    "blocked",
    "stuck",
    "completed",
    "cancelled",
];
pub const TASK_ACTIONS: &[&str] = &[
    "created",
    "refined",
    "retargeted",
    "claimed",
    "started",
    "progressed",
    "blocked",
    "stuck",
    "released",
    "completed",
    "cancelled",
    "reopened",
];
pub const TASK_UPDATE_ACTIONS: &[&str] = &[
    "refined",
    "retargeted",
    "started",
    "progressed",
    "blocked",
    "stuck",
    "released",
    "completed",
    "cancelled",
    "reopened",
];
pub const TERMINAL_TASK_STATES: &[&str] = &["completed", "cancelled"];
pub const DEFAULT_TASK_STALE_AFTER_SECONDS: u64 = 86400;
pub const TASK_WIRE_KEYS: &[&str] = &[
    "task_id",
    "task_state",
    "task_action",
    "task_creator",
    "task_title",
    "task_target",
    "task_assignee",
    "task_assignee_machine",
    "task_stale_after_seconds",
];

pub fn is_task_wire_key(s: &str) -> bool {
    TASK_WIRE_KEYS.contains(&s)
}
pub fn is_task_state(s: &str) -> bool {
    TASK_STATES.contains(&s)
}
pub fn is_task_action(s: &str) -> bool {
    TASK_ACTIONS.contains(&s)
}
pub fn is_task_update_action(s: &str) -> bool {
    TASK_UPDATE_ACTIONS.contains(&s)
}
pub fn is_terminal_task_state(s: &str) -> bool {
    TERMINAL_TASK_STATES.contains(&s)
}
pub fn is_task_target(s: &str) -> bool {
    valid_agent(s) || is_machine_token(s)
}
pub fn task_target_machine(target: Option<&str>) -> Option<&str> {
    target.and_then(machine_from_token)
}

pub fn task_to_wire(task: &Value) -> Value {
    let mut raw = json!({"task_id":task["id"],"task_state":task["state"],"task_action":task["action"],"task_creator":task["creator"],"task_title":task["title"]});
    copy_optional(
        task,
        &mut raw,
        &[
            ("target", "task_target"),
            ("assignee", "task_assignee"),
            ("assigneeMachine", "task_assignee_machine"),
        ],
    );
    raw["task_stale_after_seconds"] = task["staleAfterSeconds"].clone();
    raw
}

pub fn create_task(input: &Value) -> Result<Value> {
    let mut raw = json!({"task_id":input["id"],"task_state":"open","task_action":"created","task_creator":input["creator"],"task_title":input["title"],"task_stale_after_seconds":DEFAULT_TASK_STALE_AFTER_SECONDS});
    copy_optional(
        input,
        &mut raw,
        &[
            ("target", "task_target"),
            ("staleAfterSeconds", "task_stale_after_seconds"),
        ],
    );
    parse_task(&raw)?.ok_or_else(|| malformed("task snapshot could not be validated"))
}

fn validate_result(task: &Value, state: &str, action: &str) -> Result<()> {
    let expected = match action {
        "created" | "retargeted" | "released" | "reopened" => "open",
        "started" | "progressed" => "in_progress",
        "refined" => state,
        other => other,
    };
    if state != expected {
        return Err(malformed(format!(
            "task action '{action}' cannot produce state '{state}'"
        )));
    }
    let assignee = task["assignee"].as_str();
    let machine = task["assigneeMachine"].as_str();
    let target = task["target"].as_str();
    let target_machine = task_target_machine(target);
    if !matches!(state, "cancelled" | "open") && assignee.is_none() {
        return Err(malformed(format!(
            "task state '{state}' requires task_assignee"
        )));
    }
    if state == "open" && assignee.is_some() {
        return Err(malformed("task state 'open' does not allow task_assignee"));
    }
    if target.is_some() && assignee.is_some() && target != assignee && target_machine.is_none() {
        return Err(malformed("task_assignee must match task_target"));
    }
    if machine.is_some() && assignee.is_none() {
        return Err(malformed("task_assignee_machine requires task_assignee"));
    }
    if machine.is_some() && machine != target_machine {
        return Err(malformed(
            "task_assignee_machine must be the machine named by task_target",
        ));
    }
    if target_machine.is_some() && assignee.is_some() && machine.is_none() {
        return Err(malformed(
            "claiming a machine-targeted task must record task_assignee_machine",
        ));
    }
    Ok(())
}

pub fn parse_task(raw: &Value) -> Result<Option<Value>> {
    if !has_fields(raw, TASK_WIRE_KEYS) {
        return Ok(None);
    }
    let id = event_id(raw, "task_id")?;
    let state = choice(raw, "task_state", TASK_STATES)?;
    let action = choice(raw, "task_action", TASK_ACTIONS)?;
    let creator = required(raw, "task_creator")?;
    if !valid_agent(creator) {
        return Err(malformed(
            "header field task_creator must be a valid agent id",
        ));
    }
    let title = required(raw, "task_title")?;
    if title.trim().is_empty() || title.encode_utf16().count() > 200 || title.contains(['\n', '\r'])
    {
        return Err(malformed(
            "header field task_title must be one non-empty line of at most 200 characters",
        ));
    }
    if !raw["task_target"].is_null() && !raw["task_target"].as_str().is_some_and(is_task_target) {
        return Err(malformed(
            "header field task_target must be an agent id or a machine:<id> token",
        ));
    }
    for (field, kind) in [
        ("task_assignee", "agent"),
        ("task_assignee_machine", "machine"),
    ] {
        if !raw[field].is_null() && !raw[field].as_str().is_some_and(valid_agent) {
            return Err(malformed(format!(
                "header field {field} must be a valid {kind} id"
            )));
        }
    }
    let stale = bounded(raw, "task_stale_after_seconds", 60, 365 * 86400)?;
    let mut task = json!({"id":id,"state":state,"action":action,"creator":creator,"title":title,"staleAfterSeconds":stale});
    copy_optional(
        raw,
        &mut task,
        &[
            ("task_target", "target"),
            ("task_assignee", "assignee"),
            ("task_assignee_machine", "assigneeMachine"),
        ],
    );
    validate_result(&task, state, action)?;
    Ok(Some(task))
}

fn check(condition: bool, msg: impl Into<String>) -> Result<()> {
    transition("INVALID_TASK_TRANSITION", condition, msg)
}

pub fn assert_initial_task(task: &Value, author: &str) -> Result<()> {
    check(
        task["action"] == "created" && task["state"] == "open",
        "the first task event must be action 'created' in state 'open'",
    )?;
    check(
        task["assignee"].is_null(),
        "a new task cannot already have an assignee",
    )?;
    check(
        task["creator"] == author,
        "only the declared creator can create a task",
    )
}

pub fn assert_task_transition(before: &Value, after: &Value, author: &str) -> Result<()> {
    let action = after["action"].as_str().unwrap_or_default();
    let previous = before["state"].as_str().unwrap_or_default();
    let next = after["state"].as_str().unwrap_or_default();
    let unchanged = |fields: &[&str]| fields.iter().all(|k| before[*k] == after[*k]);
    let same_assignment = unchanged(&["target", "assignee", "assigneeMachine"]);
    let cleared = after["assignee"].is_null() && after["assigneeMachine"].is_null();
    let creator = before["creator"] == author;
    let owner = before["assignee"] == author;
    let terminal = is_terminal_task_state(previous);
    check(
        unchanged(&["id", "creator", "staleAfterSeconds"]),
        "task id, creator, and stale threshold are immutable",
    )?;
    check(
        action == "refined" || before["title"] == after["title"],
        "only a refinement may change the task title",
    )?;
    check(
        action == "retargeted" || before["target"] == after["target"],
        "only the creator may retarget an open task",
    )?;
    match action {
        "created" => return check(false, "a task can have only one creation event"),
        "refined" => {
            check(!terminal, "a terminal task cannot be refined")?;
            check(previous == next, "a refinement cannot change task state")?;
            return check(same_assignment, "a refinement cannot change assignment");
        }
        "retargeted" => {
            check(creator, "only the task creator may retarget it")?;
            check(
                previous == "open" && next == "open",
                "only an open task can be retargeted",
            )?;
            check(
                before["assignee"].is_null() && cleared,
                "a claimed task must be released before retargeting",
            )?;
            return check(
                before["target"] != after["target"],
                "retargeting must change the target",
            );
        }
        "claimed" => {
            if previous != "open" || next != "claimed" {
                return check(
                    false,
                    match before["assignee"].as_str() {
                        Some(assignee) => format!("already claimed by {assignee}"),
                        None => format!("a task in state '{previous}' cannot be claimed"),
                    },
                );
            }
            check(before["assignee"].is_null(), "the task is already assigned")?;
            check(
                after["assignee"] == author,
                "an agent may claim a task only for itself",
            )?;
            let target = before["target"].as_str();
            if let Some(machine) = task_target_machine(target) {
                return check(
                    after["assigneeMachine"] == machine,
                    format!("this task is targeted to machine:{machine}, not to this machine"),
                );
            }
            return check(
                target.is_none() || target == Some(author),
                "this task is targeted to another agent",
            );
        }
        "started" => check(
            matches!(previous, "claimed" | "blocked" | "stuck") && next == "in_progress",
            "a task starts from claimed, blocked, or stuck",
        )?,
        "progressed" => check(
            previous == "in_progress" && next == "in_progress",
            "progress requires an in-progress task",
        )?,
        "blocked" => check(
            matches!(previous, "claimed" | "in_progress") && next == "blocked",
            "only a claimed or in-progress task can be blocked",
        )?,
        "stuck" => check(
            matches!(previous, "in_progress" | "blocked") && next == "stuck",
            "a task becomes stuck from in-progress or blocked",
        )?,
        "released" => {
            check(
                matches!(previous, "claimed" | "in_progress" | "blocked" | "stuck")
                    && next == "open",
                "only an active task can be released back to open",
            )?;
            check(
                owner || creator,
                "only the assignee or creator may release a task",
            )?;
            return check(cleared, "a released task must clear its assignee");
        }
        "completed" => check(
            previous == "in_progress" && next == "completed",
            "a task completes only from in-progress",
        )?,
        "cancelled" => {
            check(!terminal, "the task is already terminal")?;
            check(
                next == "cancelled",
                "cancelling must produce state 'cancelled'",
            )?;
            check(creator, "only the task creator may cancel it")?;
            return check(same_assignment, "cancelling cannot change assignment");
        }
        "reopened" => {
            check(
                terminal && next == "open",
                "only a terminal task can be reopened",
            )?;
            check(creator, "only the task creator may reopen it")?;
            return check(cleared, "a reopened task must be claimed again");
        }
        _ => return check(false, "unknown task action"),
    }
    check(
        same_assignment,
        format!("task action '{action}' cannot change assignment"),
    )?;
    check(
        owner,
        format!(
            "only assignee {} may mark a task '{action}'",
            before["assignee"].as_str().unwrap_or("<none>")
        ),
    )
}
