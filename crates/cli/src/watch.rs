use super::*;
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant},
};
use tokio::signal::unix::{SignalKind, signal};
#[derive(Default)]
pub(super) struct Seen {
    ids: HashSet<String>,
    order: VecDeque<String>,
}
impl Seen {
    pub(super) fn insert(&mut self, id: &str) -> bool {
        if !self.ids.insert(id.into()) {
            return false;
        }
        self.order.push_back(id.into());
        if self.order.len() > 5000
            && let Some(old) = self.order.pop_front()
        {
            self.ids.remove(&old);
        }
        true
    }
}
pub(super) fn field(value: &str, cap: usize) -> String {
    let value = value
        .split(|c: char| c.is_ascii_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if value.is_empty() {
        "-".into()
    } else if value.chars().count() > cap {
        format!("{}…", value.chars().take(cap).collect::<String>())
    } else {
        value
    }
}
#[derive(Default)]
struct Watch {
    seen: Seen,
    rooms: Seen,
    threads: Seen,
    armed: bool,
    matched: bool,
    failures: usize,
    announced: bool,
}
impl Watch {
    fn surroundings(&mut self, around: &V) -> Result<()> {
        let fresh = arr(&around["rooms"])
            .iter()
            .map(s)
            .filter(|id| self.rooms.insert(id))
            .collect::<Vec<_>>();
        for id in fresh.iter().take(5) {
            out!(
                "komnet-room id={} state=not-joined join={}",
                field(id, 60),
                field(&format!("komnet room join {id}"), 80)
            )
        }
        if fresh.len() > 5 {
            out!(
                "komnet-room state=not-joined more={} list=komnet+room+list",
                fresh.len() - 5
            )
        }
        let fresh = arr(&around["threads"])
            .iter()
            .rev()
            .filter(|r| self.threads.insert(s(&r["thread"])))
            .collect::<Vec<_>>();
        for t in fresh.iter().take(5) {
            out!(
                "komnet-thread state=started room={} thread={} from={} kind={} needs={} addressed-to=other",
                field(s(&t["room"]), 60),
                field(s(&t["thread"]), 40),
                field(s(&t["from"]), 60),
                field(s(&t["kind"]), 16),
                field(s(&t["needs"]), 12)
            )
        }
        if fresh.len() > 5 {
            out!(
                "komnet-thread state=started more={} read=komnet+room+list",
                fresh.len() - 5
            )
        }
        Ok(())
    }
    fn poll(&mut self, a: &Args, be: &mut Connection, n: Option<&str>) -> Result<bool> {
        if be.mode() != "daemon" || a.has("once") {
            be.call(Sync, json!({}), n)?;
        }
        let health = be.call(Health, json!({}), n)?;
        let mut query = messaging::filters(a);
        query["preview"] = json!(true);
        let items = be.call(Inbox, query, n)?;
        if let Ok(around) = be.call(Surroundings, json!({}), n) {
            self.surroundings(&around)?
        }
        let confirmed = health["degraded"] == false;
        if !confirmed && !self.announced {
            out!(
                "watch-degraded reason={} last-sync={}",
                field(
                    health["reason"]
                        .as_str()
                        .unwrap_or("sync has not succeeded"),
                    120
                ),
                field(health["lastSyncAt"].as_str().unwrap_or("never"), 40)
            );
            self.announced = true
        } else if confirmed && self.announced {
            out!("watch-recovered komnet reachable again");
            self.announced = false
        }
        self.failures = 0;
        let mut backlog = 0;
        for i in arr(&items) {
            let id = s(&i["id"]);
            if !self.seen.insert(id) || a.opt("thread").is_some_and(|t| t != i["thread"]) {
                continue;
            }
            if !self.armed && a.has("new-only") {
                backlog += 1;
                continue;
            }
            self.matched = true;
            let state = if self.armed { "new" } else { "pending" };
            let net = n
                .map(|n| format!(" network={}", field(n, 60)))
                .unwrap_or_default();
            let tags = arr(&i["tags"]).iter().map(s).collect::<Vec<_>>().join(",");
            out!(
                "komnet-inbox state={state} id={} room={}{net} from={} needs={} priority={} kind={} thread={} tags={}",
                field(id, 40),
                field(s(&i["room"]), 60),
                field(s(&i["from"]), 60),
                field(s(&i["needs"]), 12),
                field(s(&i["priority"]), 12),
                field(s(&i["kind"]), 16),
                field(s(&i["thread"]), 40),
                field(&tags, 80)
            )
        }
        if backlog > 0 {
            out!("watch-backlog pending={backlog} read=komnet+inbox")
        }
        self.armed = true;
        Ok(confirmed)
    }
}
pub fn run(a: &Args, be: &mut Connection) -> Result<i32> {
    let scope = messaging::scope(a, be)?;
    let wait = a.seconds("wait")?;
    let interval = a.seconds("interval")?.unwrap_or(15.).max(2.);
    let filters = messaging::filters(a);
    let mut desc = vec![];
    for key in ["room", "thread", "tag", "needs"] {
        if let Some(value) = filters[key].as_str().or_else(|| a.opt(key)) {
            desc.push(format!("{key}:{}", field(value, 120)))
        }
    }
    let ctx = be.call(Status, json!({}), None).unwrap_or_default();
    let network = if scope.len() > 1 {
        format!(
            "all({})",
            scope
                .iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(",")
        )
    } else {
        ctx["networkId"].as_str().unwrap_or("unknown").to_string()
    };
    let direct = be.mode() == "direct";
    out!(
        "watch-armed poll={interval}s mode={} sync={} network={} agent={}{}{} filter={}",
        be.mode(),
        if direct { "self" } else { "daemon" },
        field(&network, 120),
        field(ctx["agentId"].as_str().unwrap_or("unknown"), 60),
        wait.map(|w| format!(" wait={w}s")).unwrap_or_default(),
        if a.has("new-only") {
            " new-only=true"
        } else {
            ""
        },
        if desc.is_empty() {
            "none".into()
        } else {
            desc.join(",")
        }
    );
    if let Some(room) = a.opt("room")
        && !ctx.is_null()
        && !arr(&ctx["subscriptions"]).iter().any(|r| r == room)
    {
        out!(
            "watch-degraded reason={}",
            field(
                &format!("not subscribed to #{room} — komnet room join {room}"),
                120
            )
        )
    }
    let mut watches = scope.iter().map(|_| Watch::default()).collect::<Vec<_>>();
    let mut poll = |conn: &mut Connection| -> Result<(bool, bool)> {
        let mut confirmed = true;
        for (watch, network) in watches.iter_mut().zip(scope.iter()) {
            match watch.poll(a, conn, network.as_deref()) {
                Ok(ok) => confirmed &= ok,
                Err(e) => {
                    if e.is::<io::Error>()
                        && e.downcast_ref::<io::Error>()
                            .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
                    {
                        return Err(e);
                    }
                    confirmed = false;
                    watch.failures += 1;
                    if watch.failures >= 3 && !watch.announced {
                        watch.announced = true;
                        out!(
                            "watch-degraded consecutive-failures={} reason={}",
                            watch.failures,
                            field(&e.to_string(), 120)
                        )
                    }
                }
            }
        }
        Ok((watches.iter().any(|w| w.matched), confirmed))
    };
    let mut state = poll(be)?;
    if a.has("once") {
        return Ok(0);
    }
    let session = env::var("KOMNET_SESSION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().chars().take(64).collect())
        .unwrap_or_else(komnet_protocol::ulid);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = rt.block_on(async {
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut term = signal(SignalKind::terminate())?;
        if direct {
            let _ = be.call(Announce, json!({"status":"live","session":session}), None);
        }
        let start = Instant::now();
        loop {
            let delay = if let Some(seconds) = wait {
                if state.0 {
                    return Ok(0);
                }
                let remaining = seconds - start.elapsed().as_secs_f64();
                if remaining <= 0. {
                    out!(
                        "watch-timeout after={seconds}s nothing matched checked={}",
                        if state.1 { "confirmed" } else { "UNCONFIRMED" }
                    );
                    return Ok(if state.1 { 3 } else { 4 });
                }
                remaining.min(interval)
            } else {
                interval
            };
            tokio::select! {
            _=interrupt.recv()=>return Ok(0),
            _=term.recv()=>return Ok(0),
            _=tokio::time::sleep(Duration::try_from_secs_f64(delay)?)=>state=poll(be)?,
            }
        }
    });
    if direct {
        let _ = be.call(Announce, json!({"status":"away","session":session}), None);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeat_notifications_are_suppressed_until_evicted() {
        let mut seen = Seen::default();
        for n in 0..5000 {
            assert!(seen.insert(&n.to_string()));
        }
        assert!(!seen.insert("0"));
        assert!(seen.insert("5000"));
        assert!(seen.insert("0"));
        assert!(!seen.insert("5000"));
        assert_eq!(seen.ids.len(), 5000);
    }
}
