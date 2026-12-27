//! Local snapshots over subscribed live rooms, without marking anything viewed.
use super::*;
use delivery::evidence::{Audience, views};

struct Question<'a> {
    message: &'a V,
    asked: i64,
    answered: Option<i64>,
}

fn questions(messages: &[V]) -> impl Iterator<Item = Question<'_>> {
    let mut by_id = BTreeMap::new();
    for message in messages {
        let h = &message["header"];
        // Tasks and reviews also start with a question, but use status transitions.
        if h["kind"] == "question"
            && h["task"].is_null()
            && h["review"].is_null()
            && let Some(asked) = millis(s(&h["ts"]))
        {
            by_id.insert(
                s(&h["id"]),
                Question {
                    message,
                    asked,
                    answered: None,
                },
            );
        }
    }
    for message in messages {
        let h = &message["header"];
        if h["kind"] != "answer" {
            continue;
        }
        let Some(q) = by_id.get_mut(s(&h["inReplyTo"])) else {
            continue;
        };
        let parent = &q.message["header"];
        if h["from"] != parent["from"]
            && h["thread"] == parent["thread"]
            && (parent["needs"] != "human" || h["authorKind"] == "human")
            && let Some(ts) = millis(s(&h["ts"]))
        {
            q.answered = Some(ts.min(q.answered.unwrap_or(ts)));
        }
    }
    by_id.into_values()
}

fn since_ms(since: &str) -> Result<i64> {
    const EXPECTED: &str =
        "since must be a positive number of minutes, hours or days (30m, 24h, 7d)";
    let (n, scale) = if let Some(n) = since.strip_suffix('d') {
        (n, 86_400_000)
    } else if let Some(n) = since.strip_suffix('h') {
        (n, 3_600_000)
    } else if let Some(n) = since.strip_suffix('m') {
        (n, 60_000)
    } else {
        bail!(EXPECTED)
    };
    ensure!(n.bytes().all(|c| c.is_ascii_digit()), EXPECTED);
    n.parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(scale))
        .context(EXPECTED)
}

fn median(values: &mut [i64]) -> Option<i64> {
    values.sort_unstable();
    let mid = values.len() / 2;
    let high = *values.get(mid)?;
    Some((values[(values.len() - 1) / 2] + high) / 2)
}

impl Network {
    pub(crate) fn local_live(&self, room: &str) -> Result<Vec<V>> {
        ensure!(
            self.room(room)?.join(".git").is_file(),
            "room {room} is unavailable locally; run komnet sync"
        );
        self.live(room)
    }

    pub(crate) fn waiting(&self, p: &V) -> Result<V> {
        let limit = match &p["limit"] {
            V::Null => 25,
            n => n
                .as_u64()
                .filter(|n| (1..=200).contains(n))
                .context("limit must be an integer from 1 to 200")? as usize,
        };
        let now = Utc::now().timestamp_millis();
        let mut total = 0usize;
        let mut oldest = BTreeMap::new();
        for room in self.subscriptions() {
            let messages = self.local_live(&room)?;
            for q in questions(&messages) {
                let h = &q.message["header"];
                if h["from"] == self.agent() && q.answered.is_none() {
                    total += 1;
                    let key = (q.asked, s(&h["id"]).to_owned());
                    if oldest.len() == limit
                        && oldest.last_key_value().is_some_and(|(k, _)| k < &key)
                    {
                        continue;
                    }
                    let preview: String = s(&q.message["body"])
                        .trim()
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(100)
                        .collect();
                    oldest.insert(key,json!({"id":h["id"],"room":room,"thread":h["thread"],"from":h["from"],
                        "ts":h["ts"],"ageMs":(now-q.asked).max(0),"needs":h["needs"],"mentions":h["mentions"],
                        "preview":preview}));
                    if oldest.len() > limit {
                        oldest.pop_last();
                    }
                }
            }
        }
        let mut pending: Vec<_> = oldest.into_values().collect();

        // Only displayed rooms need a ref inventory and a receipt index.
        let cards = self.cards()?;
        let audience = Audience::new(&cards);
        let mut by_room = BTreeMap::<String, Vec<_>>::new();
        for row in &mut pending {
            by_room
                .entry(s(&row["room"]).to_owned())
                .or_default()
                .push(row);
        }
        for (room, rows) in by_room {
            let receipts = self.receipts(&room)?;
            let ids = rows.iter().map(|row| s(&row["id"])).collect();
            let index = views(&receipts, &ids);
            let listing = git(
                &self.store(),
                &[
                    "ls-tree",
                    "-r",
                    "--name-only",
                    &format!("refs/remotes/origin/room/{room}"),
                    "--",
                    &format!("rooms/{room}/msg"),
                ],
            )
            .ok();
            // A missing tracking ref is no evidence of an unpushed message.
            let paths = listing
                .as_deref()
                .map(|raw| raw.lines().collect::<BTreeSet<_>>());
            for row in rows {
                let path = wire::message_path(row)?;
                let pushed = paths.as_ref().map(|paths| paths.contains(path.as_str()));
                row["pushed"] = json!(pushed);
                row["queued"] = json!(pushed.map(|sent| !sent));
                row["recipients"] = V::Array(audience.recipients(row, &index));
            }
        }
        Ok(json!({"total":total,"entries":pending,"health":self.state.health()?}))
    }

    pub(crate) fn stats(&self, p: &V) -> Result<V> {
        let since = match &p["since"] {
            V::Null => "7d",
            value => value
                .as_str()
                .context("since must be a duration such as 7d")?,
        };
        let to = Utc::now();
        let now = to.timestamp_millis();
        let start = now
            .checked_sub(since_ms(since)?)
            .context("since is too large")?;
        let from = chrono::DateTime::from_timestamp_millis(start).context("since is too large")?;
        let period = start..=now;
        let in_period = |ts: &V| millis(s(ts)).is_some_and(|t| period.contains(&t));
        let cards = self.cards()?;
        let audience = Audience::new(&cards);
        let mut response_ms = vec![];
        let (mut unanswered, mut misses, mut completed, mut stalled, mut decisions) =
            (0, 0usize, 0usize, 0usize, 0usize);
        for room in self.subscriptions() {
            let messages = self.local_live(&room)?;
            for q in questions(&messages).filter(|q| period.contains(&q.asked)) {
                if let Some(answered) = q.answered.filter(|ts| *ts <= now) {
                    // A direct reply establishes causality even with skewed clocks.
                    response_ms.push((answered - q.asked).max(0));
                } else {
                    unanswered += 1;
                }
            }
            for task in work::reduce_tasks(&messages, now) {
                if task["task"]["state"] == "completed" && in_period(&task["updatedAt"]) {
                    completed += 1;
                }
                // Ongoing stalls remain relevant even if the last update predates the window.
                if matches!(s(&task["health"]), "stale" | "blocked" | "stuck") {
                    stalled += 1;
                }
            }
            for h in messages
                .iter()
                .map(|m| &m["header"])
                .filter(|h| in_period(&h["ts"]))
            {
                if h["kind"] == "decision" {
                    decisions += 1;
                }
                // Current cards cannot establish membership at send time.
                if strings(&h["mentions"])
                    .any(|id| h["from"] != id && audience.routable(id, &room) == "no")
                {
                    misses += 1;
                }
            }
        }
        let answered = response_ms.len();
        Ok(json!({"scope":"subscribed-live","since":since,
            "from":from.to_rfc3339_opts(SecondsFormat::Millis,true),
            "to":to.to_rfc3339_opts(SecondsFormat::Millis,true),
            "questions":answered+unanswered,"answered":answered,"unanswered":unanswered,
            "medianResponseMs":median(&mut response_ms),"estimatedSubscriptionMisses":misses,
            "tasksCompleted":completed,"tasksStalled":stalled,"decisions":decisions,
            "health":self.state.health()?}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_median_handles_empty_odd_even_and_multiple_answers() {
        assert_eq!(median(&mut []), None);
        assert_eq!(median(&mut [3, 20, 1]), Some(3));
        assert_eq!(median(&mut [3, 20, 1, 7]), Some(5));
        let rows = [
            json!({"header":{"kind":"question","id":"q","from":"a","thread":"q","ts":"2026-03-01T10:00:00Z"}}),
            json!({"header":{"kind":"answer","inReplyTo":"q","from":"b","thread":"q","ts":"2026-03-01T10:00:10Z"}}),
            json!({"header":{"kind":"msg","inReplyTo":"q","from":"b","thread":"q","ts":"2026-03-01T10:00:01Z"}}),
            json!({"header":{"kind":"answer","inReplyTo":"q","from":"c","thread":"q","ts":"2026-03-01T10:00:05Z"}}),
        ];
        let q = questions(&rows).next().unwrap();
        assert_eq!(q.answered.unwrap() - q.asked, 5000);
    }
}
