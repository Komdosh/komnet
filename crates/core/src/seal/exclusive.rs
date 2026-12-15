//! Bridge the optional npm Sealer.exclusive callback. A synchronous Git step
//! starts only after the caller has acquired its lock. Returning "release"
//! lets that lock go before the next fetch. No JS objects cross threads.
use super::*;
use std::cell::RefCell;
use std::sync::{LazyLock, Mutex, mpsc};

enum Event {
    Boundary(bool, Vec<String>),
    Done(Result<V>, Vec<String>),
}
pub(super) struct Gate {
    events: mpsc::Sender<Event>,
    resume: mpsc::Receiver<()>,
    logs: RefCell<Vec<String>>,
}
struct Job {
    events: mpsc::Receiver<Event>,
    resume: mpsc::Sender<()>,
}
static JOBS: LazyLock<Mutex<BTreeMap<String, Job>>> = LazyLock::new(Mutex::default);

impl Gate {
    fn pause(&self, release: bool) -> Result<()> {
        self.events
            .send(Event::Boundary(release, self.logs.take()))
            .map_err(|_| anyhow!("cancelled seal"))?;
        self.resume
            .recv_timeout(Duration::from_secs(600))
            .context("seal callback cancelled or timed out")
    }
    pub(super) fn log(&self, info: String) {
        self.logs.borrow_mut().push(info);
    }
}

pub(super) struct Step<'a> {
    _lock: Option<Lock>,
    gate: Option<&'a Gate>,
}
impl Drop for Step<'_> {
    fn drop(&mut self) {
        if let Some(gate) = self.gate {
            let _ = gate.pause(true);
        }
    }
}
impl Room<'_> {
    pub(super) fn step(&self) -> Result<Step<'_>> {
        let lock = if let Some(gate) = self.gate {
            gate.pause(false)?;
            None
        } else {
            Some(Lock::acquire_with(
                &self.net.dir.join("lock"),
                &json!({"timeoutMs":600_000}),
            )?)
        };
        Ok(Step {
            _lock: lock,
            gate: self.gate,
        })
    }
}
fn advance(id: String, job: Job) -> Result<V> {
    match job.events.recv().context("lost Sealer worker")? {
        Event::Done(result, logs) => Ok(json!({"value":result?,"logs":logs})),
        Event::Boundary(release, logs) => {
            let reply = json!({"job":id,"release":release,"logs":logs});
            JOBS.lock().unwrap().insert(id, job);
            Ok(reply)
        }
    }
}

fn start(work: impl FnOnce(&Gate) -> Result<V> + Send + 'static) -> Result<V> {
    let (events, rx) = mpsc::channel();
    let (tx, resume) = mpsc::channel();
    let id = wire::ulid();
    let key = id.clone();
    let runner = transport::take_git_runner();
    thread::Builder::new()
        .name("sealer".into())
        .spawn(move || {
            let gate = Gate {
                events,
                resume,
                logs: RefCell::default(),
            };
            let result = match runner {
                Some(runner) => transport::with_git_runner(runner, || work(&gate)),
                None => work(&gate),
            };
            let _ = gate.events.send(Event::Done(result, gate.logs.take()));
            JOBS.lock().unwrap().remove(&key);
        })?;
    advance(
        id,
        Job {
            events: rx,
            resume: tx,
        },
    )
}

pub(super) fn handle(method: &str, args: &[V]) -> Result<V> {
    if method == "begin" {
        let args = args.to_vec();
        return start(move |gate| standalone("seal", &args, Some(gate)));
    }
    let id = args
        .first()
        .and_then(V::as_str)
        .context("missing seal job")?;
    let job = JOBS.lock().unwrap().remove(id);
    if method == "cancel" {
        return Ok(V::Null);
    }
    let job = job.context("unknown seal job")?;
    job.resume.send(()).context("cancelled seal")?;
    advance(id.to_owned(), job)
}

#[test]
fn callbacks_alternate_and_resume_without_network_lock() -> Result<()> {
    let mut event = start(|gate| {
        for i in 0..2 {
            gate.pause(false)?;
            let _guard = Step {
                _lock: None,
                gate: Some(gate),
            };
            gate.log(i.to_string());
        }
        Ok(json!({"sealed":2}))
    })?;
    for i in 0..2 {
        assert_eq!(event["release"], false);
        event = handle("resume", &[event["job"].clone()])?;
        assert_eq!(event["release"], true);
        assert_eq!(event["logs"], json!([i.to_string()]));
        event = handle("resume", &[event["job"].clone()])?;
    }
    assert_eq!(event["value"]["sealed"], 2);
    Ok(())
}
