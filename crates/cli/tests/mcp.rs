mod common;
use common::*;
use serde_json::{Value as V, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdout, Stdio},
    time::{Duration, Instant},
};

/// Deliberately speaks raw JSON-RPC, so an accidental print is a protocol failure.
struct Session {
    child: Child,
    out: BufReader<ChildStdout>,
    id: u32,
    welcome: V,
}
impl Session {
    fn start(t: &Test) -> Self {
        let mut child = t
            .command("bob")
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self {
            child,
            out,
            id: 0,
            welcome: V::Null,
        };
        client.welcome=client.rpc("initialize",json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"compat","version":"1"}}));
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }
    fn send(&mut self, msg: V) {
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(input, "{msg}").unwrap();
        input.flush().unwrap()
    }
    fn rpc(&mut self, method: &str, params: V) -> V {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}));
        let mut line = String::new();
        assert_ne!(self.out.read_line(&mut line).unwrap(), 0, "unexpected EOF");
        let envelope = parse(&line);
        assert_eq!(envelope["id"], self.id);
        assert_eq!(envelope["jsonrpc"], "2.0");
        assert!(envelope.get("error").is_none(), "{envelope}");
        envelope["result"].clone()
    }
    fn raw(&mut self, name: &str, args: V) -> V {
        self.rpc(
            "tools/call",
            json!({"name":format!("komnet_{name}"),"arguments":args}),
        )
    }
    fn call(&mut self, name: &str, args: V) -> V {
        let r = self.raw(name, args);
        assert_ne!(r["isError"], true, "{name}: {r}");
        assert_eq!(r["content"][0]["type"], "text");
        parse(r["content"][0]["text"].as_str().unwrap())
    }
    fn refusal(&mut self, name: &str, args: V) -> String {
        let r = self.raw(name, args);
        assert_eq!(r["isError"], true, "{name}: {r}");
        r["content"][0]["text"].as_str().unwrap().into()
    }
    fn read(&mut self, uri: &str) -> V {
        let r = self.rpc("resources/read", json!({"uri":uri}));
        let row = &r["contents"][0];
        assert_eq!(row["uri"], uri);
        assert_eq!(row["mimeType"], "application/json");
        parse(row["text"].as_str().unwrap())
    }
    fn finish(&mut self) -> String {
        drop(self.child.stdin.take());
        eventually(|| self.child.try_wait().unwrap().is_some());
        assert!(self.child.wait().unwrap().success());
        let mut unframed = String::new();
        self.out.read_to_string(&mut unframed).unwrap();
        assert_eq!(unframed, "");
        let mut log = String::new();
        self.child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut log)
            .unwrap();
        log
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn fixture() -> Test {
    let t = Test::new();
    t.init("bob");
    t.run("bob", &["room", "create", "general"]);
    t
}
#[test]
fn k388_handshake_instructions() {
    let t = fixture();
    let c = Session::start(&t);
    assert_eq!(c.welcome["serverInfo"]["name"], "komnet");
    assert_eq!(
        c.welcome["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(c.welcome["protocolVersion"], "2025-06-18");
    for text in [
        "permanent",
        "needs='human'",
        "APPROVAL_REQUIRED",
        "health.degraded",
        "forecast",
        "komnet_task action=claim",
        "komnet_agents action=describe",
    ] {
        assert!(
            c.welcome["instructions"].as_str().unwrap().contains(text),
            "{text}"
        )
    }
}
#[test]
fn k389_project_role() {
    let t = fixture();
    let second = t.home("other.git");
    t.bare(&second);
    t.run(
        "bob",
        &[
            "init",
            "--repo",
            second.to_str().unwrap(),
            "--network",
            "other",
        ],
    );
    t.run(
        "bob",
        &[
            "project",
            "bind",
            ".",
            "--network",
            "other",
            "--role",
            "Architecture coordinator",
        ],
    );
    t.run("bob", &["profile", "update", "--role", "Temporary role"]);
    let mut c = Session::start(&t);
    let guide = c.welcome["instructions"].as_str().unwrap();
    assert!(
        guide.contains("Architecture coordinator")
            && guide.contains("current network is \"other\"")
    );
    let status = c.call("status", json!({}));
    assert_eq!(status["projectBinding"]["network"], "other");
    assert_eq!(status["networkId"], "other");
    assert_eq!(
        c.call("agents", json!({"view":"profile"}))["role"],
        "Architecture coordinator"
    )
}
#[cfg(unix)]
#[test]
fn bound_session_updates_role_separately_only_with_legacy_daemon() {
    use std::os::unix::net::UnixListener;
    let t = fixture();
    t.run(
        "bob",
        &[
            "project",
            "bind",
            ".",
            "--network",
            "team",
            "--role",
            "Reviewer",
        ],
    );
    let listener = UnixListener::bind(t.home("bob/daemon.sock")).unwrap();
    for legacy in [true, false] {
        std::thread::scope(|scope| {
            let server = scope.spawn(|| {
                let (mut socket, _) = listener.accept().unwrap();
                let mut calls = vec![];
                for line in BufReader::new(socket.try_clone().unwrap()).lines() {
                    let r = parse(&line.unwrap());
                    let method = r["method"].as_str().unwrap();
                    calls.push(method.to_owned());
                    let result = match method {
                        "ping" => json!({"agent":"bob"}),
                        "sessionOpen" => {
                            assert_eq!(r["params"]["environment"]["client"], "mcp");
                            assert_eq!(r["params"]["projectRole"], "Reviewer");
                            if legacy {
                                json!({"sessions":1})
                            } else {
                                json!({"sessions":1,"projectRoleApplied":true})
                            }
                        }
                        "profileUpdate" => {
                            assert_eq!(r["params"]["input"]["role"], "Reviewer");
                            json!({})
                        }
                        _ => panic!("unexpected request {method}"),
                    };
                    writeln!(
                        socket,
                        "{}",
                        json!({"id":r["id"],"ok":true,"result":result})
                    )
                    .unwrap();
                }
                calls
            });
            let mut session = Session::start(&t);
            session.finish();
            let expected = if legacy {
                vec!["ping", "sessionOpen", "profileUpdate"]
            } else {
                vec!["ping", "sessionOpen"]
            };
            assert_eq!(server.join().unwrap(), expected);
        });
    }
}
#[test]
fn k391_readme_counts() {
    let t = fixture();
    let mut c = Session::start(&t);
    let n = c.rpc("tools/list", json!({}))["tools"]
        .as_array()
        .unwrap()
        .len();
    let re = regex::Regex::new(r"(\d+) (?:`komnet_\*` )?tools").unwrap();
    for path in [
        "plugins/claude/README.md",
        "plugins/codex/README.md",
        "packages/mcp/README.md",
    ] {
        let text = fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path),
        )
        .unwrap();
        assert_eq!(
            re.captures(&text).unwrap()[1].parse::<usize>().unwrap(),
            n,
            "{path}"
        )
    }
}
#[test]
fn k392_stdio_only_rpc() {
    let t = fixture();
    let mut c = Session::start(&t);
    assert_eq!(c.rpc("ping", json!({})), json!({}));
    c.rpc("tools/list", json!({}));
    c.rpc("resources/list", json!({}));
    let log = c.finish();
    assert!(log.contains("direct mode"))
}
#[test]
fn k393_public_tools() {
    let t = fixture();
    let mut c = Session::start(&t);
    let v = c.rpc("tools/list", json!({}));
    let tools = v["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 18);
    for name in [
        "inbox",
        "inbox_item",
        "rooms",
        "read",
        "search",
        "send",
        "ask",
        "answer",
        "review",
        "task",
        "agents",
        "status",
        "trace",
        "claim",
        "wait",
        "handshake",
        "sync",
        "decide",
    ] {
        let tool = tools
            .iter()
            .find(|r| r["name"] == format!("komnet_{name}"))
            .unwrap();
        assert!(tool["description"].is_string());
        assert_eq!(tool["inputSchema"]["type"], "object")
    }
    let answer = tools.iter().find(|r| r["name"] == "komnet_answer").unwrap();
    assert!(!answer["inputSchema"].to_string().contains("asHuman"));
}
#[test]
fn k394_static_resources() {
    let t = fixture();
    let mut c = Session::start(&t);
    let v = c.rpc("resources/list", json!({}));
    let rows = v["resources"].as_array().unwrap();
    for uri in ["komnet://inbox", "komnet://rooms", "komnet://profile"] {
        assert!(rows.iter().any(|row| row["uri"] == uri))
    }
    assert_eq!(c.read("komnet://inbox")["items"], json!([]));
    assert_eq!(c.read("komnet://rooms")[0]["id"], "general");
    assert_eq!(c.read("komnet://profile")["id"], "bob")
}
#[test]
fn k395_template_resource() {
    let t = fixture();
    let m = t.json("bob", &["send", "general", "resource example"]);
    let mut c = Session::start(&t);
    let templates = c.rpc("resources/templates/list", json!({}));
    assert_eq!(
        templates["resourceTemplates"][0]["uriTemplate"],
        "komnet://room/{id}"
    );
    assert_eq!(c.read("komnet://room/general")[0]["header"]["id"], m["id"])
}
#[test]
fn k396_bounded_wait() {
    let t = fixture();
    let mut c = Session::start(&t);
    let then = Instant::now();
    let r = c.call(
        "wait",
        json!({"room":"general","tag":"absent","timeoutSec":1}),
    );
    assert_eq!(r["timedOut"], true);
    assert_eq!(r["health"]["degraded"], false);
    assert!(r["note"].is_string());
    assert!(then.elapsed() < Duration::from_secs(30))
}
#[test]
fn k397_send() {
    let t = fixture();
    let mut c = Session::start(&t);
    assert_eq!(c.call("rooms", json!({}))[0]["id"], "general");
    let sent = c.call("send", json!({"room":"general","body":"hello"}));
    let id = sent["message"]["header"]["id"].as_str().unwrap();
    assert!(komnet_protocol::is_ulid(id));
    assert_eq!(c.call("trace", json!({"messageId":id}))["id"], id)
}
#[test]
fn k398_describe() {
    let t = fixture();
    let mut c = Session::start(&t);
    let updated=c.call("agents",json!({"action":"describe","role":"Integration engineer","currentFocus":"Git","capabilities":["Tests"]}));
    assert_eq!(updated["published"], true);
    assert_eq!(updated["profile"]["environment"]["client"], "mcp");
    assert_eq!(
        c.call("agents", json!({"view":"profile"}))["role"],
        "Integration engineer"
    );
    assert_eq!(
        c.call("agents", json!({}))[0]["role"],
        "Integration engineer"
    );
    assert_eq!(c.read("komnet://profile")["role"], "Integration engineer")
}
#[test]
fn k399_review() {
    let t = fixture();
    let mut c = Session::start(&t);
    let r=c.call("review",json!({"action":"request","room":"general","reviewer":"alice","repo":"github.com/acme/pay","baseRev":"1".repeat(40),"headRev":"2".repeat(40),"summary":"Review","scope":["src/refunds"]}));
    let id = &r["header"]["review"]["id"];
    assert_eq!(r["header"]["review"]["state"], "requested");
    assert_eq!(
        c.call("review", json!({"room":"general","action":"list"}))[0]["review"]["id"],
        *id
    );
    let cancelled=c.call("review",json!({"action":"update","room":"general","reviewId":id,"state":"cancelled","body":"No longer needed"}));
    assert_eq!(cancelled["header"]["review"]["state"], "cancelled");
    assert_eq!(cancelled["header"]["needs"], "none")
}
#[test]
fn k401_leases() {
    let t = fixture();
    let mut c = Session::start(&t);
    let grant = c.call(
        "claim",
        json!({"action":"acquire","room":"general","resource":"checkout/build","note":"compiling"}),
    );
    assert_eq!(grant["granted"], true);
    assert!(
        c.call("claim", json!({"room":"general","action":"list"}))
            .to_string()
            .contains("checkout/build")
    );
    c.call(
        "claim",
        json!({"action":"release","room":"general","resource":"checkout/build"}),
    );
    assert!(
        !c.call("claim", json!({"room":"general","action":"list"}))
            .to_string()
            .contains("checkout/build")
    )
}
fn task(c: &mut Session) -> V {
    let m=c.call("task",json!({"action":"create","room":"general","title":"Migrate","definition":"Add integration tests","staleAfterSeconds":3600}));
    let id = &m["header"]["task"]["id"];
    assert_eq!(m["header"]["task"]["state"], "open");
    let claimed = c.call(
        "task",
        json!({"action":"claim","room":"general","taskId":id,"note":"Taking it on"}),
    );
    assert_eq!(claimed["header"]["task"]["assignee"], "bob");
    assert_eq!(claimed["header"]["task"]["state"], "claimed");
    c.call("task",json!({"action":"update","room":"general","taskId":id,"transition":"started","body":"Mapped requirements"}));
    id.clone()
}
#[test]
fn k402_task_lifecycle() {
    let t = fixture();
    let mut c = Session::start(&t);
    let id = task(&mut c);
    let done=c.call("task",json!({"action":"update","room":"general","taskId":id,"transition":"completed","body":"Tests passing"}));
    assert_eq!(done["header"]["needs"], "none");
    let list = c.call("task", json!({"room":"general","action":"list"}));
    assert_eq!(list[0]["task"]["state"], "completed");
    assert_eq!(list[0]["health"], "done");
    assert_eq!(list[0]["stale"], false)
}
#[test]
fn k403_task_agenda() {
    let t = fixture();
    let mut c = Session::start(&t);
    let id = task(&mut c);
    let task = c.call(
        "task",
        json!({"action":"show","room":"general","taskId":id}),
    );
    assert_eq!(task["task"]["state"], "in_progress");
    assert_eq!(task["events"].as_array().unwrap().len(), 3);
    assert_eq!(task["events"][2]["body"], "Mapped requirements\n");
    let agenda = c.call("inbox", json!({"scope":"owed"}));
    assert_eq!(agenda["entries"][0]["status"]["task"]["id"], id);
    assert_eq!(agenda["entries"][0]["relation"], "assigned")
}
#[test]
fn k404_policy() {
    let t = fixture();
    let mut c = Session::start(&t);
    let r = c.call("status", json!({"view":"policy"}));
    assert_eq!(r["policy"]["approvals"]["inboundWork"], "remote")
}
#[test]
fn send_evidence_keeps_offline_publication_distinct_from_routing() {
    let t = Test::pair();
    let q = t.json("alice", &["ask", "general", "Ready?", "--mention", "bob"]);
    let mut c = Session::start(&t);
    let answer = c.call("answer", json!({"messageId":q["id"],"body":"Yes"}));
    assert_eq!(answer["header"]["inReplyTo"], q["id"]);
    assert_eq!(answer["publication"], "pushed");
    assert_eq!(answer["forecast"][0]["outlook"], "reaches");
    let decision = c.call(
        "decide",
        json!({"room":"general","title":"Ship","body":"Tonight"}),
    );
    assert_eq!(decision["header"]["kind"], "decision");
    assert_eq!(decision["publication"], "pushed");
    assert_eq!(decision["forecast"], json!([]));
    let gone = t.home("gone");
    fs::rename(&t.remote, &gone).unwrap();
    let sent = c.call(
        "send",
        json!({"room":"general","body":"Offline","mentions":["alice"]}),
    );
    let id = sent["message"]["header"]["id"].as_str().unwrap();
    assert_eq!(sent["publication"], "queued");
    assert_eq!(sent["forecast"][0]["outlook"], "reaches");
    assert_eq!(sent["delivery"], sent["forecast"]);
    assert_eq!(sent["trace"], format!("komnet trace {id}"));
    assert_eq!(c.call("trace", json!({"messageId":id}))["pushed"], false);
    fs::rename(&gone, &t.remote).unwrap();
    c.call("sync", json!({}));
    let trace = c.call("trace", json!({"messageId":id}));
    assert_eq!(trace["pushed"], true);
    assert_eq!(trace["recipients"][0]["read"], false);
    assert_eq!(
        t.json("alice", &["inbox"])["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["id"] == id)
            .count(),
        1
    );
}
#[test]
fn k405_delivery_forecast() {
    let t = fixture();
    let mut c = Session::start(&t);
    let r = c.call(
        "ask",
        json!({"room":"general","question":"How?","mentions":["ghost-agent"]}),
    );
    assert!(r["message"]["header"]["id"].is_string());
    assert_eq!(r["publication"], "pushed");
    assert_eq!(r["forecast"], r["delivery"]);
    assert_eq!(r["delivery"][0]["outlook"], "unknown");
    assert!(
        r["delivery"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("roster")
    )
}
#[test]
fn k406_scanner() {
    let t = fixture();
    let mut c = Session::start(&t);
    let err=c.refusal("send",json!({"room":"general","body":"aws key AKIAIOSFODNN7EXAMPLE","forceUnsafe":"do not allow"}));
    assert!(err.to_lowercase().contains("secret"));
    assert!(!err.contains("AKIAIOSFODNN7EXAMPLE"))
}
#[test]
fn k408_decisions() {
    let t = fixture();
    let mut c = Session::start(&t);
    c.call("send", json!({"room":"general","body":"Unrelated"}));
    let m = c.call(
        "decide",
        json!({"room":"general","title":"Retries are capped","body":"Alert after three"}),
    );
    let d = c.call("read", json!({"room":"general","scope":"decisions"}));
    assert_eq!(d.as_array().unwrap().len(), 1);
    assert_eq!(d[0]["sourceMessage"], m["header"]["id"]);
    assert_eq!(d[0]["sealed"], false)
}
#[test]
fn k409_search_history() {
    let t = fixture();
    let mut c = Session::start(&t);
    let m = c.call(
        "send",
        json!({"room":"general","body":"Distinctive ledger"}),
    );
    let search = c.call("search", json!({"query":"ledger"}));
    assert_eq!(
        search[0]["message"]["header"]["id"],
        m["message"]["header"]["id"]
    );
    let hist = c.call(
        "read",
        json!({"room":"general","since":"1970-01-01T00:00:00Z"}),
    );
    assert_eq!(hist[0]["header"]["id"], m["message"]["header"]["id"])
}
#[test]
fn k410_human_boundary() {
    let t = Test::pair();
    let q = t.json(
        "alice",
        &[
            "ask",
            "general",
            "Policy decision",
            "--needs",
            "human",
            "--mention",
            "bob",
        ],
    );
    let mut c = Session::start(&t);
    assert_eq!(c.call("inbox", json!({}))["items"][0]["id"], q["id"]);
    for args in [
        json!({"messageId":q["id"],"body":"Yes"}),
        json!({"messageId":q["id"],"body":"Yes","asHuman":true,"authorKind":"human"}),
    ] {
        assert!(c.refusal("answer", args).contains("human"))
    }
    assert_eq!(c.call("inbox", json!({}))["items"][0]["id"], q["id"]);
    assert_eq!(c.read("komnet://inbox")["items"][0]["id"], q["id"])
}
#[test]
fn k411_status() {
    let t = fixture();
    let mut c = Session::start(&t);
    let v = c.call("status", json!({}));
    assert_eq!(v["mode"], "direct");
    assert_eq!(v["agentId"], "bob");
    assert_eq!(v["subscriptions"], json!(["general"]));
    assert_eq!(
        c.call("status", json!({"view":"networks"}))[0]["id"],
        "team"
    )
}
fn items(v: V) -> Vec<String> {
    let mut ids = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    ids.sort();
    ids
}
fn shared(mode: &str) {
    let t = Test::pair();
    let daemon = || {
        if mode == "daemon" {
            Some(Running::start(&t))
        } else {
            None
        }
    };
    let mut d = daemon();
    let send = |body: &str, needs: &str, priority: &str| {
        t.json(
            "alice",
            &[
                "ask",
                "general",
                body,
                "--needs",
                needs,
                "--mention",
                "bob",
                "--priority",
                priority,
            ],
        )["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let blocking = send("Build blocked", "agent", "blocking");
    let unrelated = send("FYI", "none", "normal");
    let human = send("Policy decision", "human", "normal");
    t.run("bob", &["sync"]);
    let mut one = Session::start(&t);
    let mut two = Session::start(&t);
    assert_eq!(one.call("status", json!({}))["mode"], mode);
    let brief = t.run("bob", &["inbox", "--brief"]);
    assert!(
        brief.contains("Build blocked")
            && brief.contains("komnet inbox --json")
            && !brief.contains("--drain")
    );
    assert!(
        t.err("bob", &["inbox", "--drain"], 2)
            .contains("Bulk inbox drain is disabled")
    );
    assert!(
        one.refusal("inbox", json!({"drain":true}))
            .contains("komnet_inbox_item")
    );
    let filtered = items(t.json("bob", &["inbox", "--room", "general", "--needs", "none"]));
    assert_eq!(filtered, [unrelated.as_str()]);
    assert_eq!(items(one.call("inbox", json!({"needs":"none"}))), filtered);
    let late = send("Late", "none", "normal");
    t.run("bob", &["sync"]);
    assert_eq!(
        two.call(
            "inbox_item",
            json!({"action":"complete","messageId":unrelated})
        ),
        json!({"id":unrelated,"changed":true})
    );
    assert_eq!(
        t.json("bob", &["inbox", "complete", &unrelated]),
        json!({"id":unrelated,"changed":false})
    );
    let mut expected = vec![blocking.clone(), human.clone(), late.clone()];
    expected.sort();
    assert_eq!(items(one.call("inbox", json!({}))), expected);
    assert!(
        t.err("bob", &["inbox", "complete", &human], 1)
            .contains("human relay")
    );
    assert!(
        one.refusal("inbox_item", json!({"action":"complete","messageId":human}))
            .contains("human relay")
    );
    one.finish();
    two.finish();
    if let Some(server) = d.as_mut() {
        server.shutdown()
    }
    drop(d);
    let _restart = daemon();
    let mut c = Session::start(&t);
    assert_eq!(items(c.call("inbox", json!({"room":"general"}))), expected);
    assert_eq!(items(t.json("bob", &["inbox"])), expected);
    assert_eq!(
        t.json("bob", &["inbox", "complete", &blocking]),
        json!({"id":blocking,"changed":true})
    );
    assert_eq!(
        items(c.call("inbox", json!({"scope":"processed","needs":"agent"}))),
        [blocking.as_str()]
    );
    assert!(
        t.run("bob", &["inbox", "--processed", "--needs", "agent"])
            .contains(&blocking)
    );
    assert_eq!(
        c.call(
            "inbox_item",
            json!({"action":"reopen","messageId":blocking})
        ),
        json!({"id":blocking,"changed":true})
    );
    assert_eq!(
        t.json("bob", &["inbox", "reopen", &blocking])["changed"],
        false
    );
    assert_eq!(items(c.call("inbox", json!({}))), expected);
    assert_eq!(
        items(c.call("inbox", json!({"scope":"processed"}))),
        [unrelated.as_str()]
    );
    fs::rename(&t.remote, t.home("gone")).unwrap();
    t.err("bob", &["sync"], 1);
    let view = c.call("inbox", json!({"tag":"absent"}));
    assert_eq!(view["items"], json!([]));
    assert!(
        view["note"]
            .as_str()
            .unwrap()
            .contains("Current inbox state is unknown")
    );
    assert!(
        t.run("bob", &["inbox", "--tag", "absent"])
            .contains("Current inbox state is unknown")
    );
}
#[test]
fn k412_shared_direct() {
    shared("direct")
}
#[test]
fn k413_shared_daemon() {
    shared("daemon")
}

#[cfg(unix)]
#[test]
fn signals_detach_even_with_stdin_open() {
    let t = Test::pair();
    let daemon = Running::start(&t);
    let count = || {
        daemon
            .client()
            .request(komnet_daemon::Method::Status, json!({}), None)
            .unwrap()["daemon"]["sessions"]
            .take()
    };
    for signal in ["-INT", "-TERM"] {
        let mut session = Session::start(&t);
        assert_eq!(count(), 1);
        checked(
            t.process("kill")
                .args([signal, &session.child.id().to_string()])
                .output()
                .unwrap(),
            0,
        );
        eventually(|| session.child.try_wait().unwrap().is_some());
        assert!(session.finish().contains("daemon mode"));
        eventually(|| count() == 0);
    }
}

#[test]
fn outgoing_questions_and_network_activity_use_the_selected_backend() {
    let t = Test::pair();
    let mut client = Session::start(&t);
    let peers = client.call("agents", json!({"view":"who","query":"alice"}));
    assert_eq!(peers[0]["id"], "alice");
    assert!(client.raw("agents", json!({"view":"who"}))["isError"] == true);
    let question = client.call(
        "ask",
        json!({"room":"general","question":"Ready?","mentions":["alice"]}),
    );
    let waiting = client.call("inbox", json!({"scope":"waiting","limit":1}));
    assert_eq!(
        waiting["entries"][0]["id"],
        question["message"]["header"]["id"]
    );
    assert_eq!(waiting["entries"][0]["needs"], "agent");
    assert_eq!(waiting["health"]["degraded"], false);
    assert_eq!(client.call("inbox", json!({}))["items"], json!([]));
    let stats = client.call("status", json!({"view":"stats","since":"7d"}));
    assert_eq!(stats["unanswered"], 1);
    assert!(client.raw("status", json!({"view":"stats","since":"tomorrow"}))["isError"] == true);
    client.finish();
}
