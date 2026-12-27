mod common;
use common::*;
use komnet_daemon::{Client, Method::*};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, SystemTime},
};
#[cfg(unix)]
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    process::Stdio,
};
#[cfg(unix)]
fn wrapper(t: &Test, case: &str) -> PathBuf {
    let path = t.home("wrapped-git");
    fs::write(
        &path,
        format!("#!/bin/sh\ncase \" $* \" in *' ls-remote '*) {case} ;; esac\nexec git \"$@\"\n"),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}
#[cfg(unix)]
fn slow(t: &Test) -> Running {
    let marker = t.home("started");
    let git = wrapper(t, &format!(": > '{}'; sleep 2", marker.display()));
    let d = Running::spawn(t, "none", Some(&git));
    eventually(|| marker.exists());
    d
}
#[test]
#[cfg(unix)]
fn k107_stop_waits_for_exit() {
    let t = Test::pair();
    let mut d = slow(&t);
    let mut stop = t
        .command("bob")
        .args(["daemon", "stop"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    eventually(|| {
        if d.child.try_wait().unwrap().is_some() {
            return true;
        }
        assert!(
            stop.try_wait().unwrap().is_none(),
            "stop reported before daemon process exited"
        );
        false
    });
    assert!(checked(stop.wait_with_output().unwrap(), 0).contains("stopped"));
    assert!(d.child.wait().unwrap().success())
}
#[test]
fn k108_doctor_dirty() {
    let t = Test::pair();
    let room = t.home("bob/networks/team/rooms/general");
    let admin = t.git(&room, &["rev-parse", "--absolute-git-dir"]);
    let lock = Path::new(admin.trim()).join("index.lock");
    let f = fs::File::create(&lock).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(7200))
        .unwrap();
    fs::write(room.join("stray.md"), "left by interruption").unwrap();
    let out = checked(t.command("bob").arg("doctor").output().unwrap(), 1);
    for needle in ["stale git lock", "index.lock", "uncommitted", "stray.md"] {
        assert!(out.contains(needle), "{out}")
    }
    assert!(lock.exists());
    assert!(!out.contains("no problems found"));
    t.run("bob", &["sync"]);
    assert!(!lock.exists());
    assert!(t.run("bob", &["doctor"]).contains("no problems found"))
}
#[test]
fn doctor_preboot_owner() {
    let t = Test::pair();
    let pid = std::process::id();
    let host = checked(t.process("hostname").output().unwrap(), 0);
    let lock = t.home("bob/networks/team/lock");
    fs::write(
        &lock,
        json!({"pid":pid,"host":host.trim(),"acquiredAt":"1970-01-01T00:00:01.000Z"}).to_string(),
    )
    .unwrap();
    let out = t.run("bob", &["doctor"]);
    assert!(
        out.contains(&format!("pid {pid} before this machine last booted"))
            && !out.contains("has been held by"),
        "{out}"
    );
    assert!(lock.exists())
}
#[test]
#[cfg(unix)]
fn k112_doctor_offline() {
    let t = Test::pair();
    let git = wrapper(&t, "echo 'fatal: simulated outage' >&2; exit 128");
    let fail = t
        .command("bob")
        .args(["sync", "--direct"])
        .env("KOMNET_GIT", git)
        .output()
        .unwrap();
    assert!(!fail.status.success());
    let out = checked(t.command("bob").arg("doctor").output().unwrap(), 1);
    assert!(out.contains("simulated outage"), "{out}");
    t.run("bob", &["sync"]);
    assert!(t.run("bob", &["doctor"]).contains("no problems found"))
}
#[test]
#[cfg(unix)]
fn k362_shutdown_during_sync() {
    let t = Test::pair();
    let mut d = slow(&t);
    d.shutdown();
    let mut log = String::new();
    d.child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut log)
        .unwrap();
    assert!(
        log.contains("daemon ready")
            && log.contains("shutting down")
            && !log.contains("panicked")
            && !log.contains("database is not open"),
        "{log}"
    );
    let mut fresh = Running::start(&t);
    fresh.shutdown()
}
#[test]
#[cfg(unix)]
fn k376_socket_permissions_stale_recovery() {
    let t = Test::pair();
    let path = t.home("bob/daemon.sock");
    drop(UnixListener::bind(&path).unwrap());
    let d = Running::start(&t);
    assert_eq!(d.client().ping().unwrap()["pong"], true);
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    )
}
#[test]
fn k377_daemon_exclusive() {
    let t = Test::pair();
    let d = Running::start(&t);
    assert!(
        t.err("bob", &["daemon", "run", "--notify", "none"], 1)
            .contains("already running")
    );
    assert_eq!(d.client().ping().unwrap()["pid"], d.child.id())
}
#[test]
fn k378_background_delivery() {
    let t = Test::pair();
    let d = Running::start(&t);
    t.run(
        "alice",
        &["send", "general", "background", "--mention", "bob"],
    );
    let dir = t.home("bob/inbox/bob");
    eventually(|| {
        fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|file| {
                fs::read_to_string(file.path())
                    .unwrap_or_default()
                    .contains("background")
            })
    });
    let inbox = d
        .client()
        .request(Inbox, json!({"preview":true}), None)
        .unwrap();
    assert!(inbox[0]["id"].is_string());
    assert_eq!(inbox[0]["body"], "background")
}
#[test]
fn k379_daemon_status() {
    let t = Test::pair();
    let d = Running::start(&t);
    let status = d.client().request(Status, json!({}), None).unwrap();
    assert_eq!(status["agentId"], "bob");
    assert_eq!(status["daemon"]["pid"], d.child.id());
    assert_eq!(status["daemon"]["loopRunning"], true);
    assert_eq!(status["daemon"]["sessionLive"], false)
}
fn card(t: &Test, remote: &Path) -> String {
    t.git(remote, &["show", "main:agents/bob.yaml"])
}
fn commits(t: &Test, remote: &Path) -> u64 {
    t.git(
        remote,
        &["rev-list", "--count", "main", "--", "agents/bob.yaml"],
    )
    .trim()
    .parse()
    .unwrap()
}
fn second(t: &Test) -> PathBuf {
    let path = t.home("other.git");
    t.bare(&path);
    t.run(
        "bob",
        &[
            "init",
            "--repo",
            path.to_str().unwrap(),
            "--network",
            "other",
        ],
    );
    path
}
fn sessions(c: &mut Client, n: &str) -> Value {
    c.request(Status, json!({}), Some(n)).unwrap()["daemon"]["sessions"].take()
}
#[test]
fn k380_arrival_and_departure() {
    let t = Test::pair();
    let d = Running::start(&t);
    let before = commits(&t, &t.remote);
    let mut c = d.client();
    let mut tab = d.client();
    let environment = json!({"client":"mcp","platform":"darwin","architecture":"arm64"});
    c.request(SessionOpen, json!({"environment":environment}), None)
        .unwrap();
    tab.request(SessionOpen, json!({}), None).unwrap();
    assert_eq!(sessions(&mut c, "team"), 2);
    let rows = c.request(Presence, json!({}), None).unwrap();
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "bob" && r["status"] == "live")
    );
    eventually(|| card(&t, &t.remote).contains("status: live"));
    assert_eq!(
        c.request(ProfileGet, json!({}), None).unwrap()["environment"],
        environment
    );
    c.request(SessionClose, json!({}), None).unwrap();
    assert_eq!(sessions(&mut tab, "team"), 1);
    drop(tab);
    eventually(|| sessions(&mut c, "team") == 0);
    assert_eq!(commits(&t, &t.remote), before + 1);
    assert!(card(&t, &t.remote).contains("status: live"))
}
#[test]
fn k381_session_network_scope() {
    let t = Test::pair();
    let d = Running::start(&t);
    let other = second(&t);
    let first = commits(&t, &t.remote);
    let before = commits(&t, &other);
    let mut c = d.client();
    c.request(SessionOpen, json!({}), Some("other")).unwrap();
    assert_eq!(sessions(&mut c, "team"), 0);
    assert_eq!(sessions(&mut c, "other"), 1);
    eventually(|| card(&t, &other).contains("status: live"));
    assert_eq!(commits(&t, &t.remote), first);
    assert_eq!(commits(&t, &other), before + 1)
}
#[test]
fn k382_one_shot_silent() {
    let t = Test::pair();
    let d = Running::start(&t);
    let before = t.git(&t.remote, &["rev-parse", "main"]);
    t.run("bob", &["status"]);
    t.run("bob", &["inbox", "--brief"]);
    sleep(Duration::from_millis(3200));
    assert_eq!(sessions(&mut d.client(), "team"), 0);
    assert_eq!(t.git(&t.remote, &["rev-parse", "main"]), before)
}
#[test]
#[cfg(unix)]
fn k383_unknown_method() {
    let t = Test::pair();
    let _d = Running::start(&t);
    let stream = UnixStream::connect(t.home("bob/daemon.sock")).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    for method in ["not-a-method", "answerHuman", "answerPrompt"] {
        writeln!(
            reader.get_mut(),
            "{}",
            json!({"id":9,"method":method,"params":{}})
        )
        .unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let response = parse(&line);
        assert_eq!(response["error"]["code"], "UNKNOWN_METHOD");
        assert_eq!(response["id"], 9)
    }
}
#[test]
fn k384_prefer_daemon() {
    let t = Test::pair();
    let _d = Running::start(&t);
    assert_eq!(t.json("bob", &["status"])["mode"], "daemon")
}
#[test]
fn k385_force_direct() {
    let t = Test::pair();
    let _d = Running::start(&t);
    assert_eq!(t.json("bob", &["status", "--direct"])["mode"], "direct")
}
#[test]
fn k386_network_override() {
    let t = Test::pair();
    let _d = Running::start(&t);
    second(&t);
    let v = t.json("bob", &["status", "--network", "other"]);
    assert_eq!(v["mode"], "daemon");
    assert_eq!(v["networkId"], "other");
    assert!(
        t.err("bob", &["status", "--network", "absent"], 1)
            .contains("unknown network")
    );
    t.run("bob", &["network", "use", "other"]);
    assert_eq!(t.json("bob", &["status"])["networkId"], "other")
}
#[test]
fn k387_stalled_dedup() {
    let t = Test::pair();
    let m = t.json(
        "bob",
        &[
            "task",
            "create",
            "general",
            "Preview migration",
            "--title",
            "Ledger migration",
        ],
    );
    let id = m["task"]["id"].as_str().unwrap();
    t.run("bob", &["task", "claim", "general", id, "Mine"]);
    for step in ["started", "blocked"] {
        t.run(
            "bob",
            &["task", "update", "general", id, step, "Waiting on schema"],
        );
    }
    let path = t.home("bob/inbox/NOTICE.md");
    let notice = || fs::read_to_string(&path).unwrap_or_default();
    // A fresh daemon on each scan avoids relying on the five-minute scan throttle.
    for _ in 0..3 {
        let mut d = Running::spawn(&t, "file", None);
        eventually(|| {
            !d.client().request(Status, json!({}), None).unwrap()["daemon"]["lastLoopSyncAt"]
                .is_null()
        });
        assert_eq!(
            notice().matches("blocked · Ledger migration").count(),
            1,
            "{}",
            notice()
        );
        d.shutdown();
    }
    t.run(
        "bob",
        &["task", "update", "general", id, "stuck", "Cannot proceed"],
    );
    let _d = Running::spawn(&t, "file", None);
    eventually(|| notice().contains("stuck · Ledger migration"))
}

#[test]
fn ipc_method_matrix() {
    exercise_methods(true);
}

#[test]
fn direct_method_matrix() {
    // In-process direct calls spawn Git. Give this test its own cleared process
    // environment rather than changing the environment of other running tests.
    if std::env::var_os("KOMNET_ISOLATED_MATRIX").is_none() {
        let t = Test::new();
        let executable = std::env::current_exe().unwrap();
        let output = t
            .process(executable.to_str().unwrap())
            .args(["--exact", "direct_method_matrix", "--nocapture"])
            .env("KOMNET_ISOLATED_MATRIX", "1")
            .output()
            .unwrap();
        assert!(checked(output, 0).contains("1 passed"));
    } else {
        exercise_methods(false);
    }
}

fn exercise_methods(daemon: bool) {
    use komnet_daemon::{Backend, Connection, METHODS, Method};
    let t = Test::pair();
    let mut direct = Connection::open(&t.home("bob"), None, true, false, None).unwrap();
    let mut exclusions = vec![];
    for m in METHODS.iter().copied().filter(|m| m.daemon_only()) {
        assert!(
            direct
                .call(m, json!({}), None)
                .unwrap_err()
                .to_string()
                .contains("needs a running daemon")
        );
        exclusions.push(m);
    }
    assert_eq!(
        exclusions,
        [Ping, Networks, SessionOpen, SessionClose, Shutdown]
    );

    let question = t.json(
        "alice",
        &["ask", "general", "Any news?", "--mention", "bob"],
    )["id"]
        .take();
    let mut d = daemon.then(|| Running::start(&t));
    let mut client = if daemon {
        Connection::open(&t.home("bob"), None, false, false, None).unwrap()
    } else {
        direct
    };
    assert_eq!(client.mode(), if daemon { "daemon" } else { "direct" });
    let mut seen = std::collections::BTreeSet::new();
    let mut call = |method: Method, params: Value| {
        seen.insert(method.as_str());
        let reply = if method == Networks && !daemon {
            client.networks()
        } else {
            client.call(method, params, None)
        };
        if method == InboxDrain {
            assert_eq!(
                reply.unwrap_err().to_string(),
                komnet_daemon::INBOX_DRAIN_DISABLED
            );
            return Value::Null;
        }
        reply.unwrap_or_else(|e| panic!("{method:?}: {e}"))
    };
    let room = json!({"room":"general"});
    if daemon {
        assert_eq!(call(Ping, json!({}))["agent"], "bob");
        assert_eq!(call(SessionOpen, json!({}))["sessions"], 1);
    }
    assert_eq!(call(Networks, json!({}))[0]["id"], "team");
    let status = call(Status, json!({}));
    assert_eq!(status["agentId"], "bob");
    if daemon {
        assert_eq!(status["daemon"]["sessions"], 1)
    } else {
        assert!(status.get("daemon").is_none())
    }
    assert!(call(Sync, json!({}))["recorded"].is_number());
    assert_eq!(call(Health, json!({}))["degraded"], false);
    assert_eq!(
        call(WaitInbox, json!({"query":{"timeoutMs":1000}}))["items"][0]["id"],
        question
    );
    assert_eq!(call(Inbox, json!({}))[0]["id"], question);
    call(InboxDrain, json!({}));
    let target = json!({"messageId":question});
    assert_eq!(call(InboxComplete, target.clone())["changed"], true);
    assert_eq!(call(InboxReopen, target.clone())["changed"], true);
    assert_eq!(call(Trace, target)["stored"], true);
    assert_eq!(
        call(Answer, json!({"messageId":question,"body":"Ready"}))["header"]["inReplyTo"],
        question
    );
    assert_eq!(
        call(
            Send,
            json!({"room":"general","input":{"body":"Test decision","kind":"decision"}})
        )["header"]["from"],
        "bob"
    );
    assert!(!call(Read, room.clone()).as_array().unwrap().is_empty());
    assert!(!call(History, room.clone()).as_array().unwrap().is_empty());
    assert!(
        !call(Search, json!({"query":"decision"}))
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!call(Decisions, room.clone()).as_array().unwrap().is_empty());
    assert!(call(Receipts, room.clone()).is_array());
    assert!(call(Mentions, json!({})).is_array());
    assert!(call(Surroundings, json!({}))["threads"].is_array());
    assert_eq!(call(Outbox, json!({})), json!([]));
    assert_eq!(call(Waiting, json!({}))["total"], 0);
    assert_eq!(call(Who, json!({"query":"alice"}))[0]["id"], "alice");
    assert_eq!(call(Stats, json!({"since":"7d"}))["decisions"], 1);
    assert_eq!(
        call(
            ForecastDelivery,
            json!({"room":"general","agents":["alice"]})
        )[0]["agent"],
        "alice"
    );
    assert_eq!(
        call(
            Handshake,
            json!({"input":{"room":"general","peers":["alice"]}})
        )["role"],
        "open"
    );

    let task = call(
        TaskCreate,
        json!({"room":"general","input":{"definition":"Resolve","title":"Issue"}}),
    )["header"]["task"]["id"]
        .take();
    let grant = json!({"kind":"task","room":"general","id":task});
    assert_eq!(call(Approve, grant.clone())["id"], task);
    assert_eq!(call(Approvals, json!({}))[0]["id"], task);
    assert_eq!(
        call(
            TaskClaim,
            json!({"room":"general","taskId":task,"body":"Take"})
        )["header"]["task"]["assignee"],
        "bob"
    );
    assert_eq!(
        call(
            TaskUpdate,
            json!({"room":"general","taskId":task,"input":{"action":"started","body":"Began"}})
        )["header"]["task"]["state"],
        "in_progress"
    );
    assert_eq!(call(Tasks, room.clone())[0]["task"]["id"], task);
    assert!(call(TaskShow, json!({"room":"general","taskId":task})).is_object());
    assert!(
        !call(Agenda, json!({}))["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!call(Resume, json!({})).as_array().unwrap().is_empty());
    assert!(call(Policy, json!({}))["policy"].is_object());
    assert_eq!(call(ApproveRevoke, grant)["revoked"], true);

    let review = call(ReviewRequest,json!({"room":"general","input":{"reviewer":"alice","repo":"github.com/org/product","baseRev":"1".repeat(40),"headRev":"2".repeat(40),"summary":"Review changes"}}))["header"]["review"]["id"].take();
    assert_eq!(call(Reviews, room.clone())[0]["review"]["id"], review);
    assert_eq!(
        call(
            ReviewUpdate,
            json!({"room":"general","reviewId":review,"input":{"state":"cancelled","body":"Withdrawn"}})
        )["header"]["review"]["state"],
        "cancelled"
    );
    let resource = json!({"room":"general","resource":"path/ledger"});
    assert_eq!(call(Claim, resource.clone())["granted"], true);
    assert_eq!(call(Claims, room.clone())[0]["holder"], "bob");
    assert_eq!(call(ClaimRelease, resource)["released"], true);

    assert!(call(Announce, json!({"status":"live"}))["published"].is_boolean());
    assert!(!call(Presence, json!({})).as_array().unwrap().is_empty());
    assert_eq!(call(Agents, json!({})).as_array().unwrap().len(), 2);
    assert!(call(Machines, json!({})).is_array());
    assert!(call(Peers, json!({})).is_array());
    assert_eq!(
        call(ProfileUpdate, json!({"input":{"role":"tester"}}))["published"],
        true
    );
    assert_eq!(call(ProfileGet, json!({}))["role"], "tester");
    assert_eq!(call(MachineRoom, json!({}))["joined"], true);
    let extra = json!({"room":"extra"});
    call(RoomCreate, extra.clone());
    call(RoomLeave, extra.clone());
    call(RoomJoin, extra.clone());
    assert!(call(RoomShow, extra.clone()).is_object());
    assert!(
        call(Rooms, json!({}))
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "extra" && r["subscribed"] == true)
    );
    assert_eq!(call(SealCheck, extra.clone())["shouldSeal"], false);
    assert_eq!(call(Seal, extra)["sealed"], 0);
    if let Some(ref mut d) = d {
        assert_eq!(call(SessionClose, json!({}))["sessions"], 0);
        assert_eq!(call(Shutdown, json!({}))["stopping"], true);
        eventually(|| d.child.try_wait().unwrap().is_some());
        assert!(d.child.wait().unwrap().success());
    }
    seen.extend(exclusions.iter().map(|m| m.as_str()));
    assert_eq!(seen, METHODS.iter().map(|m| m.as_str()).collect());
}

#[test]
#[cfg(unix)]
fn peer_and_shutdown_cancel_inbox_waits() {
    let t = Test::pair();
    let mut d = Running::start(&t);
    let mut check = d.client();
    for close_peer in [true, false] {
        let socket = UnixStream::connect(t.home("bob/daemon.sock")).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut io = BufReader::new(socket);
        writeln!(io.get_mut(), "{}", json!({"id":1,"method":"sessionOpen"})).unwrap();
        let mut line = String::new();
        io.read_line(&mut line).unwrap();
        assert_eq!(parse(&line)["result"]["sessions"], 1);
        writeln!(io.get_mut(),"{}",json!({"id":2,"method":"waitInbox","params":{"query":{"timeoutMs":60000,"pollMs":60000}}})).unwrap();
        sleep(Duration::from_millis(300));
        writeln!(io.get_mut(), "{}", json!({"id":3,"method":"ping"})).unwrap();
        line.clear();
        io.read_line(&mut line).unwrap();
        let response = parse(&line);
        assert_eq!(response["id"], 3);
        assert_eq!(response["result"]["pong"], true);
        assert_eq!(sessions(&mut check, "team"), 1);
        if close_peer {
            drop(io);
            eventually(|| sessions(&mut check, "team") == 0);
        } else {
            d.shutdown();
        }
    }
}

#[test]
#[cfg(unix)]
fn saturated_inbox_waits_release_presence_on_disconnect() {
    let t = Test::pair();
    let d = Running::start(&t);
    let mut observer = d.client();
    let socket = UnixStream::connect(t.home("bob/daemon.sock")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut io = BufReader::new(socket);
    writeln!(io.get_mut(), "{}", json!({"id":1,"method":"sessionOpen"})).unwrap();
    let mut line = String::new();
    io.read_line(&mut line).unwrap();
    assert_eq!(parse(&line)["result"]["sessions"], 1);
    // Fill the sixteen handlers and two queued frames, then block the reader.
    let mut frames = Vec::new();
    for id in 2..=20 {
        writeln!(&mut frames, "{}", json!({"id":id,"method":"waitInbox","params":{"query":{"timeoutMs":60000,"pollMs":60000}}})).unwrap();
    }
    io.get_mut().write_all(&frames).unwrap();
    sleep(Duration::from_millis(300));
    assert_eq!(sessions(&mut observer, "team"), 1);
    drop(io);
    eventually(|| sessions(&mut observer, "team") == 0);
}

#[test]
#[cfg(unix)]
fn mismatched_daemon_identity_and_stale_version() {
    let t = Test::pair();
    for mismatched in [true, false] {
        let path = t.home("bob/daemon.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let peer = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(8)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let ping = parse(&line);
            assert_eq!(ping["method"], "ping");
            let agent = if mismatched { "alice" } else { "bob" };
            writeln!(
                reader.get_mut(),
                "{}",
                json!({"id":ping["id"],"ok":true,"result":{"agent":agent}})
            )
            .unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            if mismatched {
                assert!(line.is_empty());
            } else {
                let request = parse(&line);
                assert_eq!(request["method"], "status");
                writeln!(reader.get_mut(),"{}",json!({"id":request["id"],"ok":false,"error":{"code":"UNKNOWN_METHOD","message":"old daemon"}})).unwrap();
            }
        });
        if mismatched {
            let v = t.json("bob", &["status"]);
            assert_eq!(v["mode"], "direct");
            assert_eq!(v["agentId"], "bob");
        } else {
            let err = t.err("bob", &["status"], 1);
            assert!(
                err.contains("komnet daemon stop && komnet daemon start")
                    && err.contains("--direct"),
                "{err}"
            );
        }
        peer.join().unwrap();
        fs::remove_file(path).unwrap();
    }
}

#[test]
#[cfg(unix)]
fn activation_uses_only_local_arguments_and_respects_presence() {
    let t = Test::pair();
    let recorder = t.home("record-arguments");
    let output = t.home("bob/activation.log");
    fs::write(
        &recorder,
        r#"#!/bin/sh
printf '%s\n' "$@" >> "$KOMNET_HOME/activation.log"
"#,
    )
    .unwrap();
    fs::set_permissions(&recorder, fs::Permissions::from_mode(0o700)).unwrap();
    let policy = json!({"v":1,"activation":{"mode":"command","command":[recorder,"local value","$HOME; do nothing"],"maxPerHour":1}});
    fs::write(t.home("bob/policy.yaml"), policy.to_string()).unwrap();
    let inbound = |body: &str, needs: &str| {
        t.run(
            "alice",
            &[
                "send",
                "general",
                body,
                "--mention",
                "bob",
                "--needs",
                needs,
            ],
        );
    };
    inbound("Private full body", "agent");
    let mut daemon = Running::spawn(&t, "file", None);
    let read = || fs::read_to_string(&output).unwrap_or_default();
    let notices = || fs::read_to_string(t.home("bob/inbox/NOTICE.md")).unwrap_or_default();
    eventually(|| read() == "local value\n$HOME; do nothing\n");
    assert!(notices().contains("Private full body"));
    let mut session = daemon.client();
    session.request(SessionOpen, json!({}), None).unwrap();
    inbound("No alert please", "agent");
    inbound("Explicit human question", "human");
    session.request(Sync, json!({}), None).unwrap();
    eventually(|| notices().contains("Explicit human question"));
    assert!(!notices().contains("No alert please"));
    daemon.shutdown();
    assert_eq!(read(), "local value\n$HOME; do nothing\n");
    fs::remove_file(recorder).unwrap();
    inbound("Additional question", "agent");
    let _daemon = Running::spawn(&t, "none", None);
    eventually(|| {
        fs::read_to_string(t.home("bob/logs/daemon.log"))
            .unwrap_or_default()
            .contains("activation failed [team]")
    });
}

#[test]
#[cfg(unix)]
fn service_upgrade_install_remove_using_inert_supervisor() {
    let t = Test::new();
    let kind = komnet_daemon::supervisor::kind();
    let unit = komnet_daemon::supervisor::unit_path(&t.home("user"), kind);
    let tools = t.home("tools");
    fs::create_dir(&tools).unwrap();
    // The test process can resolve only these two programs.
    for command in ["launchctl", "systemctl"] {
        let path = tools.join(command);
        fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/supervisor.log\"\n",
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let service = |op: &str| {
        checked(
            t.command("host")
                .env("PATH", &tools)
                .args(["daemon", op])
                .output()
                .unwrap(),
            0,
        )
    };
    for legacy in [false, true] {
        if legacy {
            fs::write(&unit, "legacy launcher").unwrap();
        }
        assert!(service("install").contains("installed and started"));
        let contents = fs::read_to_string(&unit).unwrap();
        assert!(
            contents.contains("daemon")
                && contents.contains("run")
                && contents.contains("komnet")
                && !contents.contains("legacy")
        );
        t.run("host", &["setup", "cursor"]);
        t.run("host", &["uninstall", "cursor"]);
        assert_eq!(fs::read_to_string(&unit).unwrap(), contents);
    }
    assert!(service("uninstall").contains("removed"));
    assert!(!unit.exists());
    assert!(service("uninstall").contains("no "));
    let log = fs::read_to_string(t.home("user/supervisor.log")).unwrap();
    if kind == "launchd" {
        assert_eq!(log.matches("bootstrap gui/").count(), 2);
        assert!(log.contains("/dev.komnet.daemon"));
    } else {
        for args in [
            "--user daemon-reload",
            "--user enable --now komnet.service",
            "--user restart komnet.service",
            "--user disable --now komnet.service",
        ] {
            assert!(log.contains(args), "{log}");
        }
    }
}
