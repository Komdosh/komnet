//! Collaborative work is represented only by messages in subscribed rooms.
//! No product checkout or repository access follows from review coordinates.
use super::*;

mod agenda;
mod claims;
mod reduce;

pub use agenda::{AGENDA_RELATIONS, INTERRUPT_REASONS, attention, build_agenda};
pub use claims::{current_holder, reduce_claims};
pub use reduce::{active_threads, reduce_review_tasks, reduce_task_detail, reduce_tasks};
use reduce::{review_needs, task_needs};

fn invalid_task(message: impl Into<String>) -> anyhow::Error {
    Failure("INVALID_TASK_TRANSITION", message.into()).into()
}

fn next_task(previous: &V, input: &V, agent: &str, machine: &str) -> Result<V> {
    let action = s(&input["action"]);
    if input.get("title").is_some() && action != "refined" {
        return Err(invalid_task(
            "only a refinement may provide a new task title",
        ));
    }
    if input.get("target").is_some() && action != "retargeted" {
        return Err(invalid_task(
            "only retargeting may provide a new task target",
        ));
    }
    let mut task = previous.clone();
    task["action"] = json!(action);
    match action {
        "refined" => {
            if !input["title"].is_null() {
                task["title"] = input["title"].clone()
            }
        }
        "retargeted" => match input.get("target") {
            None => {
                return Err(invalid_task(
                    "retargeting requires target=<agent> or target=null for free",
                ));
            }
            Some(V::Null) => remove(&mut task, "target"),
            Some(target) => task["target"] = target.clone(),
        },
        "claimed" => {
            task["state"] = json!("claimed");
            task["assignee"] = json!(agent);
            if wire::task_target_machine(previous["target"].as_str()).is_some() {
                task["assigneeMachine"] = json!(machine);
            }
        }
        "started" | "progressed" => task["state"] = json!("in_progress"),
        "blocked" | "stuck" | "completed" | "cancelled" => task["state"] = json!(action),
        "released" | "reopened" => {
            remove(&mut task, "assignee");
            remove(&mut task, "assigneeMachine");
            task["state"] = json!("open");
        }
        _ => return Err(invalid_task(format!("unknown task action '{action}'"))),
    }
    wire::assert_task_transition(previous, &task, agent)?;
    if input["needsHuman"] == true && !matches!(action, "blocked" | "stuck") {
        return Err(invalid_task(
            "needs:human is allowed only for a blocked or stuck task that requires a critical human decision",
        ));
    }
    // Guard before any Git write, including malformed refinements.
    wire::parse_task(&wire::task_to_wire(&task))?
        .ok_or_else(|| invalid_task("task snapshot could not be validated"))
}

fn mentions(task: &V, agent: &str) -> Vec<String> {
    let mut to = Vec::new();
    let mut add = |id: &str, include_self: bool| {
        if !id.is_empty() && (include_self || id != agent) && !to.iter().any(|x| x == id) {
            to.push(id.to_owned())
        }
    };
    add(s(&task["creator"]), false);
    if task["state"] == "open" {
        add(task["target"].as_str().unwrap_or(wire::MENTION_ROOM), true);
    } else {
        add(s(&task["target"]), false);
        add(s(&task["assignee"]), false);
    }
    if task["action"] == "claimed" && task["target"].is_null() {
        add(wire::MENTION_ROOM, true)
    }
    to
}

impl Network {
    pub(crate) fn work(&self, method: &str, p: &V) -> Result<V> {
        let room = s(&p["room"]);
        let input = &p["input"];
        let task_id = s(&p["taskId"]);
        match method {
            "approvals" | "approve" | "approveRevoke" => self.approvals(method, p),
            "agenda" => self.agenda(p),
            "resume" => self.resume(p),
            "claim" | "claimRelease" | "claims" => self.claims(method, room, p),
            "reviews" => Ok(V::Array(reduce_review_tasks(&self.live(room)?))),
            "reviewRequest" => self.review_request(room, input),
            "reviewUpdate" => self.review_update(room, s(&p["reviewId"]), input),
            "tasks" => Ok(V::Array(reduce_tasks(
                &self.live(room)?,
                Utc::now().timestamp_millis(),
            ))),
            "taskShow" => self.task_detail(room, task_id),
            "taskCreate" => self.task_create(room, input),
            "taskClaim" => {
                self.task_update(room, task_id, &json!({"action":"claimed","body":p["body"]}))
            }
            "taskUpdate" => self.task_update(room, task_id, input),
            _ => bail!("unknown method {method}"),
        }
    }

    fn task_detail(&self, room: &str, id: &str) -> Result<V> {
        self.require(room, "read")?;
        reduce_task_detail(&self.live(room)?, id, Utc::now().timestamp_millis())
            .with_context(|| format!("no task {id} in room {room}"))
    }

    fn task_create(&self, room: &str, input: &V) -> Result<V> {
        ensure!(
            !s(&input["definition"]).trim().is_empty(),
            "task definition must not be empty"
        );
        let task = wire::create_task(&json!({
            "id":wire::ulid(),"creator":self.agent(),"title":input["title"],
            "target":input["target"],"staleAfterSeconds":input["staleAfterSeconds"]
        }))?;
        self.send(
            room,
            &json!({
                "body":input["definition"],"kind":"question","needs":"agent",
                "mentions":[task["target"].as_str().unwrap_or(wire::MENTION_ROOM)],
                "priority":input["priority"].as_str().unwrap_or("normal"),
                "tags":["task","task-state:open"],"task":task
            }),
            false,
        )
    }

    fn task_update(&self, room: &str, id: &str, input: &V) -> Result<V> {
        ensure!(
            !s(&input["body"]).trim().is_empty(),
            "task update must not be empty"
        );
        let status = self.task_detail(room, id)?;
        let previous = &status["task"];
        if input["action"] == "claimed" {
            self.require_approval("task", room, id, s(&previous["creator"]))?;
        }
        let task = next_task(previous, input, self.agent(), self.machine())?;
        let state = s(&task["state"]);
        let action = s(&task["action"]);
        let needs = if input["needsHuman"] == true {
            "human"
        } else {
            task_needs(state)
        };
        let mut event = json!({
            "body":input["body"],"kind":"status","needs":needs,"mentions":mentions(&task,self.agent()),
            "tags":["task",format!("task-state:{state}"),format!("task-action:{action}")],
            "inReplyTo":status["currentMessageId"],"thread":status["thread"],"task":task
        });
        if let Some(refs) = input.get("refs") {
            event["refs"] = refs.clone()
        }
        let message = self.send(room, &event, false)?;
        // A rebase may have exposed a competing event. Keep the losing event
        // visible, but do not report the transition as accepted to its author.
        let refreshed = self.task_detail(room, id)?;
        if let Some(rejected) = arr(&refreshed["invalidEvents"])
            .iter()
            .find(|e| e["messageId"] == message["header"]["id"])
        {
            return Err(invalid_task(format!(
                "task update was not accepted: {}",
                s(&rejected["reason"])
            )));
        }
        Ok(message)
    }

    fn review_request(&self, room: &str, input: &V) -> Result<V> {
        let review = wire::create_review_task(&json!({
            "id":wire::ulid(),"requester":self.agent(),"reviewer":input["reviewer"],"repo":input["repo"],
            "baseRev":input["baseRev"],"headRev":input["headRev"],"scope":input["scope"],"deadline":input["deadline"]
        }))?;
        self.send(
            room,
            &json!({
                "body":input["summary"],"kind":"question","needs":"agent",
                "mentions":[input["reviewer"]],"tags":["review-task"],"review":review
            }),
            false,
        )
    }

    fn review_update(&self, room: &str, id: &str, input: &V) -> Result<V> {
        self.require(room, "read")?;
        let status = reduce_review_tasks(&self.live(room)?)
            .into_iter()
            .find(|entry| entry["review"]["id"] == id)
            .with_context(|| format!("no review task {id} in room {room}"))?;
        let mut review = status["review"].clone();
        let state = s(&input["state"]);
        if state == "claimed" {
            self.require_approval("review", room, id, s(&review["requester"]))?;
        }
        review["state"] = json!(state);
        wire::assert_review_transition(&status["review"], &review, self.agent())?;
        let to = match state {
            "claimed" | "reviewing" => vec![],
            "reported" | "blocked" | "needs_human" => vec![&review["requester"]],
            "discussing" if review["reviewer"] == self.agent() => vec![&review["requester"]],
            _ => vec![&review["reviewer"]],
        };
        let mut event = json!({
            "body":input["body"],"kind":"status","needs":review_needs(state),"mentions":to,
            "tags":["review-task",format!("review-state:{state}")],
            "inReplyTo":status["currentMessageId"],"thread":status["thread"],"review":review
        });
        if let Some(refs) = input.get("refs") {
            event["refs"] = refs.clone()
        }
        self.send(room, &event, false)
    }
}
