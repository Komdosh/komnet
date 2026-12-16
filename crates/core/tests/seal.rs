#![cfg(unix)] // Uses executable shell fixtures and Unix permissions.
//! Real, independent Git transports for retention and recovery tests. Failures
//! are injected at the git process boundary, after a real push when required.
use komnet_core::dispatch;
use komnet_protocol as wire;
use serde_json::{Value as V, json};
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const BRANCH: &str = "room/safety";
const LOCK: &str = "rooms/safety/.seal/lock.json";
const TX: &str = "rooms/safety/.seal/transaction.json";

const WRAPPER: &str = r#"#!/bin/sh
set -eu
fail() { echo "$1" >&2; exit 1; }
if [ -f "$HOME/git-calls" ]; then echo "$*" >> "$HOME/git-calls"; fi
case " $* " in
  *" fetch "*)
    if [ -f "$HOME/audit" ] && [ -e "$HOME/seal-agent/networks/acme/lock" ]; then
      touch "$HOME/held"
    fi
    if [ -f "$HOME/pause-after-plan" ] && [ -f "$HOME/seal-agent/networks/acme/rooms/safety/rooms/safety/.seal/transaction.json" ]; then
      mv "$HOME/pause-after-plan" "$HOME/pause"
    fi
    if [ -f "$HOME/pause" ]; then
      mv "$HOME/pause" "$HOME/entered"
      n=0
      while [ ! -f "$HOME/resume" ]; do
        sleep 0.02
        n=$((n+1))
        [ "$n" -lt 1000 ] || fail 'send blocked behind fetch'
      done
    fi
    ;;
  *" commit "*)
    if [ -f "$HOME/no-commit" ]; then fail 'commit failed'; fi
    ;;
  *" merge "*" no-renames "*" room/safety "*)
    if [ -f "$HOME/no-merge" ]; then fail 'merge failed'; fi
    if [ -f "$HOME/crash" ]; then
        git "$@"
        touch "$HOME/merged"
        n=0
        while [ -e "$HOME/crash" ]; do
            n=$((n+1))
            [ "$n" -lt 1000 ] || exit 1
            sleep 0.02
        done
        exit 1
    fi
    ;;
  *" push "*" HEAD:main "*)
    if [ -f "$HOME/no-main" ]; then
        git update-ref refs/heads/simulated HEAD
        fail 'main outage'
    fi
    if [ -f "$HOME/successor" ]; then
      git "$@"
      git clone --quiet -b room/safety "$HOME/remote.git" "$HOME/new-holder"
      cd "$HOME/new-holder"
      cp "$HOME/successor" rooms/safety/.seal/lock.json
      git commit --quiet -am successor
      git push --quiet origin HEAD:room/safety
      exit 0
    fi
    ;;
  *" push "*" room/safety:room/safety "*)
    if [ -f "$HOME/no-push" ]; then fail 'transport outage'; fi
    if [ -f "$HOME/deny" ]; then fail '! [remote rejected] safety (pre-receive hook declined)'; fi
    if [ -f "$HOME/race" ]; then fail '! [rejected] safety (fetch first)'; fi
    if [ -f "$HOME/lost" ]; then
      case "$(git log -1 --format=%s)" in
        "komnet: prune seal transaction "*)
          git "$@"
          rm "$HOME/lost"
          fail 'lost prune-push acknowledgement'
          ;;
      esac
    fi
    ;;
esac
exec git "$@"
"#;

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn publish(tree: &Path, branch: &str) {
    git(tree, &["add", "-A"]);
    git(tree, &["commit", "--quiet", "-m", "fixture"]);
    git(
        tree,
        &["push", "--quiet", "origin", &format!("HEAD:{branch}")],
    );
}

fn isolated(limit: u64, run: impl FnOnce(Fixture)) {
    let thread = thread::current();
    let name = thread.name().unwrap();
    if env::var("KOMNET_SEAL_CASE").as_deref() == Ok(name) {
        let root = PathBuf::from(env::var_os("HOME").unwrap());
        git(
            &root,
            &[
                "init",
                "--bare",
                "--quiet",
                "--initial-branch=main",
                "remote.git",
            ],
        );
        let f = Fixture::connect(&root, "seal-agent");
        let path = f.record.join("rooms/safety/room.yaml");
        let mut cfg: V = serde_yaml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        cfg["retention"]["window"] = json!({"days":3650,"messages":limit});
        fs::write(&path, serde_yaml::to_string(&cfg).unwrap()).unwrap();
        publish(&f.record, "main");
        run(f);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let wrapper = dir.path().join("instrumented-git");
    fs::write(&wrapper, WRAPPER).unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let child = Command::new(env::current_exe().unwrap())
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap())
        .env("HOME", dir.path())
        .env("TMPDIR", dir.path())
        .env("USER", "fixture")
        .env("KOMNET_SEAL_CASE", name)
        .env("KOMNET_GIT", wrapper)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "test@komnet.invalid")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "test@komnet.invalid")
        .args(["--exact", name, "--nocapture"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && out.contains("1 passed"),
        "{}{}",
        out,
        String::from_utf8_lossy(&child.stderr)
    );
}

#[derive(Clone)]
struct Fixture {
    root: PathBuf,
    home: PathBuf,
    room: PathBuf,
    record: PathBuf,
    remote: PathBuf,
}

impl Fixture {
    fn connect(root: &Path, agent: &str) -> Self {
        let home = root.join(agent);
        let dir = home.join("networks/acme");
        fs::create_dir(&home).unwrap();
        fs::write(
            home.join("machine.json"),
            json!({"id":agent,"label":agent}).to_string(),
        )
        .unwrap();
        let f = Self {
            root: root.into(),
            home,
            remote: root.join("remote.git"),
            room: dir.join("rooms/safety"),
            record: dir.join("net"),
        };
        f.call("init", json!({"agent":agent,"remote":f.remote}));
        f.call(
            if agent == "seal-agent" {
                "roomCreate"
            } else {
                "roomJoin"
            },
            json!({"title":"Safety"}),
        );
        f
    }
    fn peer(&self) -> Self {
        Self::connect(&self.root, "peer-reviewer")
    }
    fn call(&self, method: &str, mut params: V) -> V {
        params["room"] = json!("safety");
        dispatch(&self.home, Some("acme"), method, &params)
            .unwrap_or_else(|e| panic!("{method}: {e:#}"))
    }
    fn run(&self, method: &str) -> V {
        self.call(method, json!({}))
    }
    fn send(&self, input: V) -> V {
        self.call("send", json!({"input":input}))["header"]["id"].clone()
    }
    fn many(&self, items: &[&str]) -> Vec<V> {
        items
            .iter()
            .map(|body| self.send(json!({"body":body})))
            .collect()
    }
    fn four(&self) {
        self.many(&["one", "two", "three", "four"]);
    }
    fn flag(&self, name: &str) {
        fs::write(self.root.join(name), "").unwrap();
    }
    fn clear(&self, name: &str) {
        fs::remove_file(self.root.join(name)).unwrap();
    }
    fn fail(&self, msg: &str) {
        let e = dispatch(&self.home, Some("acme"), "seal", &json!({"room":"safety"})).unwrap_err();
        assert!(format!("{e:#}").contains(msg), "expected {msg}: {e:#}");
    }
    fn remote(&self, args: &[&str]) -> String {
        git(&self.remote, args)
    }
    fn files(&self, branch: &str, path: &str) -> Vec<String> {
        self.remote(&["ls-tree", "-r", "--name-only", branch, "--", path])
            .lines()
            .map(String::from)
            .collect()
    }
    fn show(&self, branch: &str, path: &str) -> String {
        self.remote(&["show", &format!("{branch}:{path}")])
    }
    fn meta(&self, key: &str) -> String {
        let db = rusqlite::Connection::open(self.home.join("networks/acme/state.db")).unwrap();
        db.query_row(
            "SELECT value FROM meta WHERE key=?1",
            [format!("{key}:safety")],
            |row| row.get(0),
        )
        .unwrap()
    }
    fn decision(&self, body: &str) -> V {
        self.send(json!({"body":body,"kind":"decision"}))
    }
    fn eight(&self) -> Vec<V> {
        let mut ids = self.many(&["one", "two"]);
        ids.push(self.decision("Refunds are partial-capable\n\nAgreed after discussion."));
        ids.extend(self.many(&["four", "five", "six", "seven", "eight"]));
        ids
    }
}
fn ids(items: &V) -> Vec<V> {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["header"]["id"].clone())
        .collect()
}

#[test]
fn k298_rejection_is_not_a_lock_race() {
    isolated(2, |f| {
        f.four();
        f.flag("deny");
        f.fail("pre-receive hook declined");
        f.clear("deny");
        f.flag("race");
        assert!(f.run("seal")["skipped"].as_str().unwrap().contains("lock"));
    });
}
#[test]
fn k299_chronological_count_boundary() {
    isolated(2, |f| {
        let first = f.many(&["old root", "middle"]);
        f.send(json!({"body":"new reply","inReplyTo":first[0]}));
        f.many(&["latest"]);
        assert_eq!(ids(&f.run("sealCheck")["toSeal"]), first);
    });
}
#[test]
fn k300_keep_open_question_and_ancestor() {
    isolated(1, |f| {
        let parent = f.send(json!({"body":"Context"}));
        let question = f.send(
            json!({"body":"Who approves?","kind":"question","needs":"human","inReplyTo":parent}),
        );
        let filler = f.many(&["one", "two", "three"]);
        let check = f.run("sealCheck");
        assert_eq!(check["preserved"], 2);
        assert_eq!(ids(&check["toSeal"]), filler[..2]);
        let result = f.run("seal");
        assert_eq!(result["sealed"], 2);
        assert_eq!(
            ids(&f.run("read")),
            vec![parent, question.clone(), filler[2].clone()]
        );
        let digest = f.show("main", result["digest"].as_str().unwrap());
        assert!(digest.contains(question.as_str().unwrap()) && digest.contains("Carried forward"));
    });
}
#[test]
fn k301_protect_only_active_reviews() {
    isolated(1, |f| {
        let peer = f.peer();
        fs::write(
            peer.home.join("policy.yaml"),
            "v: 1\napprovals:\n  inboundWork: never\n",
        )
        .unwrap();
        f.run("sync");
        let request=f.call("reviewRequest",json!({"input":{"reviewer":"peer-reviewer","repo":"github.com/acme/payments","baseRev":"1".repeat(40),"headRev":"2".repeat(40),"summary":"Review this."}}));
        let id = &request["header"]["review"]["id"];
        peer.run("sync");
        let reported = peer.call(
            "reviewUpdate",
            json!({"reviewId":id,"input":{"state":"reported","body":"Please confirm."}}),
        );
        f.run("sync");
        let filler = f.many(&["one", "two", "three"]);
        let active = f.run("sealCheck");
        assert_eq!(active["preserved"], 2);
        assert_eq!(ids(&active["toSeal"]), filler[..2]);
        let done = f.call(
            "reviewUpdate",
            json!({"reviewId":id,"input":{"state":"completed","body":"Confirmed."}}),
        );
        f.many(&["later one", "later two"]);
        let eligible = ids(&f.run("sealCheck")["toSeal"]);
        for message in &[request, reported, done] {
            assert!(eligible.contains(&message["header"]["id"]));
        }
    });
}
#[test]
fn k302_recompute_on_lock_acquisition() {
    isolated(2, |f| {
        f.four();
        let peer = f.peer();
        assert_eq!(peer.run("seal")["sealed"], 2);
        assert_eq!(f.run("sealCheck")["shouldSeal"], true);
        let result = f.run("seal");
        assert_eq!(result["sealed"], 0);
        assert!(result["skipped"].is_string());
        assert_eq!(f.files("main", "rooms/safety/digest").len(), 1);
    });
}
#[test]
fn k303_repeated_month_batches() {
    isolated(2, |f| {
        f.four();
        assert_eq!(f.run("seal")["sealed"], 2);
        f.many(&["five", "six"]);
        assert_eq!(f.run("seal")["sealed"], 2);
        let paths = f.files("main", "rooms/safety/digest");
        assert_eq!(paths.len(), 2);
        let format = regex::Regex::new(r"/\d{4}-\d{2}-[0-9a-f]{16}\.md$").unwrap();
        assert!(paths.iter().all(|p| format.is_match(p)));
        assert!(f.files("main", "rooms/safety/.seal").is_empty());
    });
}
#[test]
fn k304_distinct_utc_months_share_transaction() {
    isolated(1, |f| {
        for ts in [
            "2026-01-01T10:00:00.000Z",
            "2026-01-02T10:00:00.000Z",
            "2026-02-01T10:00:00.000Z",
        ] {
            let time = chrono::DateTime::parse_from_rfc3339(ts)
                .unwrap()
                .timestamp_millis();
            let m=wire::create_message(&json!({"id":wire::ulid_at(time as u64).unwrap(),"room":"safety","from":"seal-agent","authorKind":"agent","kind":"msg","needs":"none","body":format!("{ts}\n"),"ts":ts})).unwrap();
            let file = f.room.join(wire::message_path(&m["header"]).unwrap());
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, wire::serialize_message(&m).unwrap()).unwrap();
        }
        publish(&f.room, BRANCH);
        f.many(&["current"]);
        let result = f.run("seal");
        assert_eq!(result["sealed"], 3);
        let paths = f.files("main", "rooms/safety/digest");
        assert_eq!(paths.len(), 2);
        assert_eq!(result["digests"], json!(paths));
        assert!(paths[0].contains("/2026-01-") && paths[1].contains("/2026-02-"));
        assert_eq!(
            paths[0].rsplit_once('-').unwrap().1,
            paths[1].rsplit_once('-').unwrap().1
        );
    });
}
#[test]
fn k305_resume_lost_prune_acknowledgement() {
    isolated(2, |f| {
        f.decision("Decision title\n\nBody");
        f.many(&["two", "three", "four"]);
        f.flag("lost");
        f.fail("lost prune-push acknowledgement");
        assert_eq!(f.files(BRANCH, TX).len(), 1);
        assert_eq!(f.files(BRANCH, "rooms/safety/msg").len(), 2);
        let db = rusqlite::Connection::open(f.home.join("networks/acme/state.db")).unwrap();
        db.execute("INSERT OR REPLACE INTO meta(key,value) VALUES ('sealRetryAt:safety',''),('lastSealAt:safety',?1)",[chrono::Utc::now().to_rfc3339()]).unwrap();
        let due = f.run("roomsNeedingSeal");
        assert!(due[0]["reason"].as_str().unwrap().contains("pending"));
        assert_eq!(f.run("seal")["sealed"], 2);
        assert_eq!(f.files("main", "rooms/safety/digest").len(), 1);
        assert_eq!(f.files("main", "rooms/safety/decisions").len(), 1);
        assert!(f.files(BRANCH, TX).is_empty());
    });
}

fn reseal(f: Fixture, interrupt: bool) {
    let body =
        "The caller must reconcile against the original before retrying the next transaction.\n"
            .repeat(12);
    let first = f.decision(&format!("Retry policy\n\n{body}"));
    f.many(&["two"]);
    let second = f.decision(&format!("Ownership\n\n{body}"));
    f.many(&["four"]);
    let first_batch = f.run("sealCheck");
    assert_eq!(first_batch["toSeal"][0]["header"]["id"], first);
    assert_eq!(f.run("seal")["decisionsPromoted"], 1);
    let base = f.remote(&["merge-base", "main", BRANCH]);
    let renamed = f.remote(&[
        "diff",
        "--find-renames",
        "--diff-filter=R",
        "--name-only",
        &base,
        "main",
    ]);
    let original = "rooms/safety/decisions/0001-retry-policy.md";
    assert!(renamed.lines().any(|p| p == original), "{renamed}");
    let content = f.show("main", original);
    let kept = f.many(&["five", "six"]);
    let second_batch = f.run("sealCheck");
    assert_eq!(second_batch["toSeal"][0]["header"]["id"], second);
    if interrupt {
        let before = f.remote(&["rev-parse", "main"]);
        f.flag("no-merge");
        f.fail("merge failed");
        f.clear("no-merge");
        assert_eq!(f.remote(&["rev-parse", "main"]), before);
        assert!(f.room.join(TX).exists());
        assert_eq!(git(&f.record, &["status", "--porcelain"]), "");
    }
    let result = f.run("seal");
    assert_eq!(result["sealed"], 2);
    assert_eq!(result["decisionsPromoted"], 1);
    for batch in &[first_batch, second_batch] {
        let messages = batch["toSeal"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        for m in messages {
            let path = wire::message_path(&m["header"]).unwrap();
            let sha = f.remote(&[
                "log",
                "-1",
                "--format=%H",
                "--diff-filter=A",
                "main",
                "--",
                &path,
            ]);
            assert!(!sha.is_empty());
            assert!(
                f.show(&sha, &path)
                    .contains(&format!("id: {}", m["header"]["id"].as_str().unwrap()))
            );
        }
    }
    let decisions = f.files("main", "rooms/safety/decisions");
    assert_eq!(decisions.len(), 2);
    assert_eq!(f.show("main", original), content);
    assert!(decisions[1].contains("/0002-"));
    assert!(
        f.show("main", &decisions[1])
            .contains(&format!("source_message: {}", second.as_str().unwrap()))
    );
    assert!(f.files("main", "rooms/safety/msg").is_empty());
    assert!(f.files("main", "rooms/safety/.seal").is_empty());
    assert!(f.files(BRANCH, "rooms/safety/.seal").is_empty());
    assert_eq!(ids(&f.run("read")), kept);
}

#[test]
fn k306_promoted_decision_survives_rename_detection() {
    isolated(2, |f| reseal(f, false));
}
#[test]
fn k307_pending_merge_recovery_after_promotion() {
    isolated(2, |f| reseal(f, true));
}

fn lease(holder: &str) -> V {
    let now = chrono::Utc::now();
    json!({"v":2,"holder":holder,"token":"successor-token","acquired_at":now.to_rfc3339(),"expires_at":(now+chrono::Duration::minutes(15)).to_rfc3339()})
}
fn write_lock(f: &Fixture, record: &V) {
    let path = f.room.join(LOCK);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, record.to_string()).unwrap();
}

#[test]
fn k308_lease_loss_protects_successor() {
    isolated(2, |f| {
        f.four();
        let other = lease("successor");
        fs::write(f.root.join("successor"), other.to_string()).unwrap();
        f.fail("no longer valid");
        assert_eq!(
            serde_json::from_str::<V>(&f.show(BRANCH, LOCK)).unwrap(),
            other
        );
        assert_eq!(f.files(BRANCH, TX).len(), 1);
        assert_eq!(f.files(BRANCH, "rooms/safety/msg").len(), 4);
    });
}
#[test]
fn k309_read_only_decision() {
    isolated(3, |f| {
        let before = f.eight();
        let heads = f.remote(&["show-ref"]);
        let check = f.run("sealCheck");
        assert_eq!(check["shouldSeal"], true);
        assert_eq!(check["keeping"], 3);
        assert_eq!(ids(&check["toSeal"]), before[..5]);
        assert_eq!(ids(&f.run("read")), before);
        assert_eq!(f.remote(&["show-ref"]), heads);
    });
}
fn sealed(run: impl FnOnce(Fixture, Vec<V>, V)) {
    isolated(3, |f| {
        let before = f.eight();
        let result = f.run("seal");
        assert_eq!(result["sealed"], 5);
        assert_eq!(result["kept"], 3);
        assert!(result.get("skipped").is_none());
        run(f, before, result);
    });
}
#[test]
fn seal_matching_heads_skips_redundant_history_walks() {
    isolated(1, |f| {
        f.four();
        f.flag("git-calls");
        assert_eq!(f.run("seal")["sealed"], 3);
        let calls = fs::read_to_string(f.root.join("git-calls")).unwrap();
        let count = |needle: &str| calls.lines().filter(|line| line.contains(needle)).count();
        assert_eq!(count(" push "), 7);
        assert_eq!(
            count(" merge-base --is-ancestor refs/remotes/origin/room/safety HEAD"),
            0
        );
        assert_eq!(count(" merge-base --is-ancestor "), 3);
        assert!(f.files(BRANCH, TX).is_empty());
        assert!(f.files(BRANCH, LOCK).is_empty());
    });
}
#[test]
fn k310_merge_digest_prune() {
    sealed(|f, before, result| {
        assert_eq!(ids(&f.run("read")), before[5..]);
        assert_eq!(f.files(BRANCH, "rooms/safety/msg").len(), 3);
        assert_eq!(
            json!(f.files("main", "rooms/safety/digest")),
            json!([result["digest"]])
        );
    });
}
#[test]
fn k311_full_history_after_pruning() {
    sealed(|f, before, _| assert_eq!(ids(&f.run("history")), before));
}
#[test]
fn k312_raw_history_reachable_from_main() {
    sealed(|f, _, _| {
        let raw = f.remote(&[
            "log",
            "main",
            "--diff-filter=A",
            "--name-only",
            "--format=",
            "--",
            "rooms/safety/msg/",
        ]);
        assert_eq!(raw.lines().filter(|l| wire::is_message_path(l)).count(), 8);
    });
}
#[test]
fn k313_main_omits_raw_messages() {
    sealed(|f, _, _| assert!(f.files("main", "rooms/safety/msg/").is_empty()));
}
#[test]
fn k314_promoted_decision_metadata() {
    sealed(|f, before, result| {
        let path = "rooms/safety/decisions/0001-refunds-are-partial-capable.md";
        assert_eq!(result["decisionsPromoted"], 1);
        assert_eq!(f.files("main", "rooms/safety/decisions"), vec![path]);
        let text = f.show("main", path);
        assert!(text.contains("decided_by: seal-agent"));
        assert!(text.contains(&format!("source_message: {}", before[2].as_str().unwrap())));
    });
}
#[test]
fn k315_digest_contains_history_instructions() {
    sealed(|f, _, result| {
        let text = f.show("main", result["digest"].as_str().unwrap());
        for expected in [
            "## Participants",
            "seal-agent — 5",
            "## Decisions",
            "## Unresolved questions",
            "komnet history safety",
            "git log ",
            "../decisions/0001-refunds-are-partial-capable.md",
        ] {
            assert!(text.contains(expected), "{expected} missing from {text}");
        }
    });
}
#[test]
fn k316_idempotent_seal() {
    sealed(|f, _, _| {
        let before = f.remote(&["show-ref"]);
        let again = f.run("seal");
        assert_eq!(again["sealed"], 0);
        assert!(again["skipped"].is_string());
        assert_eq!(f.remote(&["show-ref"]), before);
    });
}
#[test]
fn k317_release_distributed_lock() {
    sealed(|f, _, _| {
        assert!(!f.room.join(LOCK).exists());
        assert!(f.files(BRANCH, "rooms/safety/.seal").is_empty());
    });
}
#[test]
fn k318_respect_legacy_lease() {
    isolated(2, |f| {
        let mut legacy = lease("other-agent");
        legacy["v"] = json!(1);
        legacy.as_object_mut().unwrap().remove("token");
        let peer = f.peer();
        write_lock(&peer, &legacy);
        publish(&peer.room, BRANCH);
        f.four();
        let result = f.run("seal");
        assert_eq!(result["sealed"], 0);
        assert!(result["skipped"].as_str().unwrap().contains("lock"));
        assert_eq!(f.show(BRANCH, LOCK), legacy.to_string());
    });
}

#[test]
fn same_agent_cannot_adopt_another_homes_lease() {
    isolated(2, |f| {
        f.four();
        let other = lease("seal-agent");
        write_lock(&f, &other);
        publish(&f.room, BRANCH);
        let before = f.remote(&["show-ref"]);
        let result = f.run("seal");
        assert_eq!(result["sealed"], 0);
        assert!(result["skipped"].as_str().unwrap().contains("lock"));
        assert_eq!(f.remote(&["show-ref"]), before);
        assert_eq!(f.run("doctor")["sealFailures"], json!([]));
    });
}

#[test]
fn same_agent_overlapping_seals_leave_one_durable_record_and_no_warning() {
    isolated(2, |f| {
        f.four();
        f.flag("pause-after-plan");
        let owner = f.clone();
        let first = thread::spawn(move || owner.run("seal"));
        let start = Instant::now();
        while !f.root.join("entered").exists() {
            assert!(start.elapsed() < Duration::from_secs(30) && !first.is_finished());
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(f.files(BRANCH, TX).len(), 1);
        let before = f.remote(&["show-ref"]);
        let second = f.call("seal", json!({"automatic":true}));
        let after = f.remote(&["show-ref"]);
        f.flag("resume");
        let result = first.join().unwrap();
        assert_eq!(second["sealed"], 0);
        assert!(second["skipped"].as_str().unwrap().contains("lock"));
        assert_eq!(after, before);
        assert_eq!(result["sealed"], 2);
        assert_eq!(f.files("main", "rooms/safety/digest").len(), 1);
        assert_eq!(f.files(BRANCH, "rooms/safety/msg").len(), 2);
        assert!(f.files(BRANCH, "rooms/safety/.seal").is_empty());
        assert_eq!(f.run("doctor")["sealFailures"], json!([]));
    });
}

fn interrupted_sync(f: Fixture, committed: bool) {
    let peer = f.peer();
    write_lock(&peer, &lease("first-sealer"));
    publish(&peer.room, BRANCH);
    f.run("sync");
    write_lock(&f, &lease("seal-agent"));
    assert!(!git(&f.room, &["status", "--porcelain"]).is_empty());
    if committed {
        git(
            &f.room,
            &["commit", "-am", "komnet: acquire seal lock (never pushed)"],
        );
    }
    write_lock(&peer, &lease("second-sealer"));
    publish(&peer.room, BRANCH);
    let id = peer.send(json!({"body":"Still there?","mentions":["seal-agent"]}));
    let report = f.run("sync");
    assert!(ids(&report["deliveredMessages"]).contains(&id), "{report}");
    assert!(!report["repaired"].as_array().unwrap().is_empty());
    assert_eq!(git(&f.room, &["status", "--porcelain"]), "");
    assert_eq!(
        git(
            &f.room,
            &["rev-list", "--count", "origin/room/safety..HEAD"]
        ),
        "0"
    );
    assert_eq!(f.run("health")["degraded"], false);
    assert_eq!(
        serde_json::from_str::<V>(&f.show(BRANCH, LOCK)).unwrap()["holder"],
        "second-sealer"
    );
}
#[test]
fn k331_sync_after_dirty_lock_file() {
    isolated(2, |f| interrupted_sync(f, false));
}
#[test]
fn k332_sync_after_unpublished_lock_commit() {
    isolated(2, |f| interrupted_sync(f, true));
}
#[test]
fn k335_clear_staged_card_before_merge() {
    isolated(2, |f| {
        f.four();
        let card = "agents/seal-agent.yaml";
        let original = f.show("main", card);
        fs::write(
            f.record.join(card),
            format!("{original}\n# interrupted write\n"),
        )
        .unwrap();
        git(&f.record, &["add", "--", card]);
        assert_eq!(f.run("seal")["sealed"], 2);
        assert_eq!(git(&f.record, &["status", "--porcelain"]), "");
        assert_eq!(f.show("main", card), original);
    });
}
#[test]
fn k336_rollback_failed_lock_commit() {
    isolated(2, |f| {
        f.four();
        f.flag("no-commit");
        f.fail("commit failed");
        assert_eq!(git(&f.room, &["status", "--porcelain"]), "");
        assert!(!f.room.join(LOCK).exists());
    });
}
#[test]
fn k337_rollback_failed_lock_push() {
    isolated(2, |f| {
        f.four();
        f.flag("no-push");
        f.fail("transport outage");
        assert_eq!(
            git(
                &f.room,
                &["rev-list", "--count", "origin/room/safety..HEAD"]
            ),
            "0"
        );
        assert_eq!(git(&f.room, &["status", "--porcelain"]), "");
    });
}
#[test]
fn k338_lease_ownership_uses_remote() {
    isolated(2, |f| {
        f.four();
        f.flag("no-main");
        f.fail("main outage");
        f.clear("no-main");
        assert_eq!(f.files(BRANCH, TX).len(), 1);
        let mut local = lease("seal-agent");
        local["token"] = json!("never-published");
        write_lock(&f, &local);
        git(&f.room, &["add", "--", LOCK]);
        git(&f.room, &["commit", "-m", "local-only lock"]);
        let unpublished = git(&f.room, &["rev-parse", "HEAD"]);
        assert_eq!(f.run("seal")["sealed"], 2);
        assert!(!f.remote(&["rev-list", BRANCH]).contains(&unpublished));
        assert!(f.files(BRANCH, TX).is_empty());
    });
}
#[test]
fn k339_send_during_fetch() {
    isolated(2, |f| {
        f.four();
        f.flag("audit");
        f.flag("pause");
        let sealer = f.clone();
        let ongoing = thread::spawn(move || sealer.run("seal"));
        let start = Instant::now();
        while !f.root.join("entered").exists() {
            assert!(
                start.elapsed() < Duration::from_secs(30) && !ongoing.is_finished(),
                "never reached fetch"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let id = f.send(json!({"body":"Sent while fetching"}));
        assert!(!ongoing.is_finished());
        f.flag("resume");
        assert_eq!(ongoing.join().unwrap()["sealed"], 3);
        assert!(!f.root.join("held").exists());
        assert!(ids(&f.run("read")).contains(&id));
    });
}
#[test]
fn k340_failure_backoff_manual_retry() {
    isolated(2, |f| {
        f.four();
        assert_eq!(f.run("roomsNeedingSeal")[0]["roomId"], "safety");
        f.flag("no-push");
        f.fail("transport outage");
        f.clear("no-push");
        assert_eq!(f.run("roomsNeedingSeal"), json!([]));
        assert_eq!(f.run("doctor")["sealFailures"][0]["failures"], 1);
        assert_eq!(f.run("seal")["sealed"], 2);
        assert_eq!(f.meta("sealRetryAt"), "");
        assert_eq!(f.run("doctor")["sealFailures"], json!([]));
    });
}

#[test]
fn seal_does_not_consume_unseen_delivery() {
    isolated(2, |f| {
        let peer = f.peer();
        f.four();
        f.run("sync");
        peer.run("sync");
        let question=peer.send(json!({"body":"Arrived before compaction","kind":"question","needs":"agent","mentions":["seal-agent"]}));
        assert_eq!(f.run("inbox"), json!([]));
        assert_eq!(f.run("seal")["sealed"], 3);
        assert!(ids(&f.run("read")).contains(&question));
        let report = f.run("sync");
        assert_eq!(ids(&report["deliveredMessages"]), vec![question.clone()]);
        assert_eq!(f.run("inbox")[0]["id"], question);
        assert_eq!(f.run("sync")["delivered"], 0);
    });
}

#[test]
fn seal_waits_for_unseen_candidate() {
    isolated(2, |f| {
        let peer = f.peer();
        f.four();
        f.run("sync");
        peer.run("sync");
        let question = peer.send(json!({"body":"Please read this", "mentions":["seal-agent"]}));
        peer.many(&["filler", "newest"]);
        let deferred = f.run("seal");
        assert_eq!(deferred["sealed"], 0);
        assert!(deferred["skipped"].as_str().unwrap().contains("sync"));
        assert!(f.files(BRANCH, TX).is_empty());
        assert_eq!(ids(&f.run("sync")["deliveredMessages"]), vec![question]);
        assert_eq!(f.run("seal")["sealed"], 5);
    });
}

fn advance_main(peer: &Fixture) {
    git(&peer.record, &["pull", "--ff-only", "origin", "main"]);
    fs::write(peer.record.join("other.txt"), "independent").unwrap();
    publish(&peer.record, "main");
}

fn queue_record(f: &Fixture) {
    fs::write(f.record.join("queued.txt"), "local").unwrap();
    git(&f.record, &["add", "queued.txt"]);
    git(&f.record, &["commit", "-m", "queued"]);
}

fn verify_recovered(f: &Fixture) {
    let source = serde_json::from_str::<V>(&f.show(BRANCH, TX)).unwrap()["source_head"]
        .as_str()
        .unwrap()
        .to_string();
    let independent = f.remote(&["rev-parse", "main"]);
    assert!(!f.run("sync")["repaired"].as_array().unwrap().is_empty());
    assert_eq!(f.show("main", "queued.txt"), "local");
    assert_eq!(f.show("main", "other.txt"), "independent");
    assert!(f.files("main", "rooms/safety/msg").is_empty());
    assert!(f.files("main", "rooms/safety/.seal").is_empty());
    assert_eq!(f.run("seal")["sealed"], 2);
    f.remote(&["merge-base", "--is-ancestor", &source, "main"]);
    f.remote(&["merge-base", "--is-ancestor", &independent, "main"]);
    assert_eq!(f.files(BRANCH, "rooms/safety/msg").len(), 2);
    assert!(f.files("main", "rooms/safety/msg").is_empty());
    assert!(f.files(BRANCH, TX).is_empty());
}

#[test]
fn interrupted_merge_preserves_record_outbox() {
    if env::var_os("SEAL_CRASH_CHILD").is_some() {
        let home = PathBuf::from(env::var_os("HOME").unwrap()).join("seal-agent");
        dispatch(&home, Some("acme"), "seal", &json!({"room":"safety"})).unwrap();
        panic!("crash not injected");
    }
    isolated(2, |f| {
        let peer = f.peer();
        f.four();
        f.run("sync");
        queue_record(&f);
        let before = git(&f.record, &["rev-parse", "HEAD"]);
        f.flag("crash");
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .env("SEAL_CRASH_CHILD", "1")
            .spawn()
            .unwrap();
        let start = Instant::now();
        while !f.root.join("merged").is_file() {
            assert!(
                child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(30)
            );
            thread::sleep(Duration::from_millis(10));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        f.clear("crash");
        let stage = f.home.join("networks/acme/seal-main");
        assert!(stage.join("rooms/safety/msg").is_dir());
        assert_eq!(git(&f.record, &["rev-parse", "HEAD"]), before);
        advance_main(&peer);
        verify_recovered(&f);
        assert!(!stage.exists());
    });
}

#[test]
fn interrupted_v2_merge_is_never_drained() {
    isolated(2, |f| {
        let peer = f.peer();
        f.four();
        f.run("sync");
        f.flag("no-main");
        f.fail("main outage");
        f.clear("no-main");
        queue_record(&f);
        let id = serde_json::from_str::<V>(&f.show(BRANCH, TX)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        git(
            &f.record,
            &[
                "merge",
                "--quiet",
                "--allow-unrelated-histories",
                "-m",
                &format!("komnet: seal safety transaction {id}"),
                BRANCH,
            ],
        );
        assert!(f.record.join("rooms/safety/msg").is_dir());
        advance_main(&peer);
        verify_recovered(&f);
    });
}

#[test]
fn completed_v2_seal_retains_ancestry_after_divergence() {
    isolated(2, |f| {
        let peer = f.peer();
        f.four();
        f.run("sync");
        f.flag("no-main");
        f.fail("main outage");
        f.clear("no-main");
        git(&f.record, &["merge", "--quiet", "--ff-only", "simulated"]);
        let complete = git(&f.record, &["rev-parse", "HEAD"]);
        let source = serde_json::from_str::<V>(&f.show(BRANCH, TX)).unwrap()["source_head"]
            .as_str()
            .unwrap()
            .to_string();
        queue_record(&f);
        advance_main(&peer);
        f.run("sync");
        assert_eq!(f.show("main", "queued.txt"), "local");
        assert_eq!(f.show("main", "other.txt"), "independent");
        f.remote(&["merge-base", "--is-ancestor", &source, "main"]);
        f.remote(&["merge-base", "--is-ancestor", &complete, "main"]);
        assert!(f.files("main", "rooms/safety/msg").is_empty());
        assert_eq!(f.run("seal")["sealed"], 2);
    });
}
