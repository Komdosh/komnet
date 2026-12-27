use super::*;

pub(super) fn race(a: &Client, b: &Client) -> Result<()> {
    let hook = a.root.join("push-barrier");
    executable(
        &hook,
        r#"#!/bin/sh
set -eu
case " $* " in
 *" push "*"room/safety"*)
    [ -s "$KOMNET_HOME/base" ] || git rev-parse HEAD^ > "$KOMNET_HOME/base"
    n=0
    until [ -s "$HOME/alice/base" ] && [ -s "$HOME/bob/base" ]; do
      n=$((n+1))
      [ "$n" -lt 1000 ] || exit 1
      sleep 0.02
    done
    if [ "$KOMNET_HOME" = "$HOME/alice" ]; then
        git "$@"
        touch "$HOME/won"
        exit 0
    fi
    until [ -f "$HOME/won" ]; do
        n=$((n+1))
        [ "$n" -lt 1000 ] || exit 1
        sleep 0.02
    done
    ;;
esac
exec git "$@"
"#,
    )?;
    let writer = |c: &Client, body: &str| -> Result<V> {
        let out = invoke(
            c.command()
                .env("KOMNET_GIT", &hook)
                .args(["--direct", "--json", "send", "safety", body]),
            0,
        )?;
        Ok(serde_json::from_slice(&out.stdout)?)
    };
    let head = a.remote(&["rev-parse", "room/safety"])?;
    let (left, right) = thread::scope(|scope| {
        let first = scope.spawn(|| writer(a, "concurrent one"));
        let second = writer(b, "concurrent two");
        (first.join().unwrap(), second)
    });
    let sent = [left?, right?];
    for c in [a, b] {
        ensure!(
            fs::read_to_string(c.home.join("base"))? == head,
            "writer did not reach the push barrier"
        );
        c.sync()?;
        let read = c.json(&["read", "safety"])?;
        for msg in &sent {
            ensure!(
                msg["delivery"] == "pushed"
                    && read
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|row| row["id"] == msg["id"])
                        .count()
                        == 1,
                "concurrent delivery missing or duplicated: {msg}"
            );
        }
    }
    let count = a.remote(&[
        "rev-list",
        "--count",
        &format!("{}..room/safety", head.trim()),
    ])?;
    ensure!(count.trim() == "2", "expected two commits: {count}");
    Ok(())
}

pub(super) fn tighten(a: &Client) -> Result<()> {
    let tree = a.dir().join("net");
    let path = "rooms/safety/room.yaml";
    let mut room: V = serde_yaml::from_str(&fs::read_to_string(tree.join(path))?)?;
    room["retention"]["window"]["messages"] = json!(1);
    a.git(&tree, &["pull", "--ff-only", "origin", "main"])?;
    fs::write(tree.join(path), serde_yaml::to_string(&room)?)?;
    a.git(&tree, &["commit", "-m", "fixture retention", "--", path])?;
    a.git(&tree, &["push", "origin", "main:main"])?;
    Ok(())
}
const TX: &str = "rooms/safety/.seal/transaction.json";
fn interrupt(c: &Client) -> Result<V> {
    let hook = c.root.join("reject-prune");
    executable(
        &hook,
        r#"#!/bin/sh
set -eu
case " $* " in
 *" push "*)
    case "$(git log -1 --format=%s)" in
        "komnet: prune seal transaction "*)
            echo "fixture interrupted before prune" >&2
            exit 1
            ;;
    esac
    ;;
esac
exec git "$@"
"#,
    )?;
    let out = invoke(
        c.command()
            .env("KOMNET_GIT", hook)
            .args(["--direct", "--json", "seal", "safety"]),
        1,
    )?;
    ensure!(
        String::from_utf8_lossy(&out.stderr).contains("fixture interrupted before prune"),
        "failed before the interruption: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tx: V = serde_json::from_str(&c.show("room/safety", TX)?)?;
    ensure!(
        tx["v"] == 1
            && tx["message_ids"]
                .as_array()
                .is_some_and(|ids| !ids.is_empty()),
        "empty transaction: {tx}"
    );
    c.remote(&[
        "merge-base",
        "--is-ancestor",
        field(&tx, "source_head")?,
        "main",
    ])?;
    Ok(tx)
}
fn complete(c: &Client, tx: &V) -> Result<()> {
    let before = c.remote(&[
        "ls-tree",
        "-r",
        "main",
        "--",
        "rooms/safety/digest",
        "rooms/safety/decisions",
    ])?;
    ensure!(
        before.contains("/digest/") && before.contains("/decisions/"),
        "first writer did not publish records"
    );
    let sealed = c.json(&["seal", "safety"])?;
    let batch = tx["message_ids"].as_array().unwrap();
    ensure!(
        sealed["sealed"] == batch.len(),
        "resumed the wrong boundary: {sealed}"
    );
    ensure!(
        c.remote(&[
            "ls-tree",
            "-r",
            "main",
            "--",
            "rooms/safety/digest",
            "rooms/safety/decisions"
        ])? == before,
        "resume duplicated or changed records"
    );
    ensure!(
        c.remote(&["ls-tree", "-r", "room/safety", "--", "rooms/safety/.seal"])?
            .trim()
            .is_empty(),
        "left an active transaction"
    );
    let history = c.json(&["history", "safety"])?;
    let live = c.json(&["read", "safety"])?;
    for id in batch {
        ensure!(
            history
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["id"] == *id)
                .count()
                == 1
                && !live.as_array().unwrap().iter().any(|m| m["id"] == *id),
            "inconsistent history for {id}"
        );
    }
    Ok(())
}
pub(super) fn resume(left: &Path, right: &Path) -> Result<()> {
    let Pair { a, b, _root } = Pair::new(left, right)?;
    tighten(&a)?;
    a.json(&["decide", "safety", "Retain context", "A durable decision."])?;
    a.json(&["send", "safety", "Eligible"])?;
    a.json(&[
        "ask",
        "safety",
        "Open need",
        "--needs",
        "human",
        "--mention",
        "bob",
    ])?;
    a.json(&["send", "safety", "Keep me"])?;
    let tx = interrupt(&a)?;
    ensure!(
        tx["message_ids"].as_array().unwrap().len() == 2
            && tx["open_question_ids"].as_array().unwrap().len() == 1,
        "wrong pinned source set: {tx}"
    );
    b.sync()?;
    complete(&b, &tx)
}

fn check_home(
    c: &Client,
    processed: &V,
    pending: &V,
    approvals: &V,
    task: &V,
    review: &V,
) -> Result<()> {
    let items = c.json(&["inbox"])?;
    let done = c.json(&["inbox", "--processed"])?;
    ensure!(
        items["items"] == *pending && done["items"] == *processed,
        "changed inbox state: pending {items}, processed {done}"
    );
    ensure!(
        c.json(&["approvals"])? == *approvals,
        "lost local approvals"
    );
    ensure!(
        c.json(&["task", "list", "safety"])? == *task,
        "changed task state"
    );
    ensure!(
        c.json(&["review", "list", "safety"])? == *review,
        "changed review state"
    );
    Ok(())
}

pub(super) fn upgrade(old: &Path, candidate: &Path) -> Result<()> {
    let Pair { a, b, _root } = Pair::new(old, old)?;
    tighten(&a)?;
    let first = a.json(&["send", "safety", "Completed locally", "--mention", "bob"])?;
    a.json(&["ask", "safety", "Remain pending", "--mention", "bob"])?;
    let task = a.json(&[
        "task",
        "create",
        "safety",
        "A bounded task.",
        "--target",
        "bob",
        "--title",
        "Keep me",
        "--stale-after",
        "60",
    ])?;
    a.json(&[
        "review",
        "request",
        "safety",
        "A live review.",
        "--reviewer",
        "bob",
        "--repo",
        "github.com/example/demo",
        "--base",
        &"1".repeat(40),
        "--head",
        &"2".repeat(40),
    ])?;
    b.sync()?;
    b.checked(&["inbox", "complete", field(&first, "id")?])?;
    b.checked(&["task", "approve", "safety", field(&task["task"], "id")?])?;
    let approvals = b.json(&["approvals"])?;
    // The pinned binary uses wall time. Wait for its minimum legal deadline
    // and prove the candidate preserves this already-stalled assignment.
    let start = Instant::now();
    let tasks = loop {
        let tasks = b.json(&["task", "list", "safety"])?;
        if tasks[0]["stale"] == true {
            break tasks;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(90),
            "task never became stale"
        );
        thread::sleep(Duration::from_secs(5));
    };
    let reviews = b.json(&["review", "list", "safety"])?;
    let pending = b.json(&["inbox"])?["items"].clone();
    let done = b.json(&["inbox", "--processed"])?["items"].clone();
    ensure!(
        done[0]["id"] == first["id"]
            && pending.as_array().is_some_and(|items| items.len() == 3)
            && approvals[0]["kind"] == "task"
            && reviews[0]["review"]["state"] == "requested",
        "incomplete reference home"
    );
    b.json(&["decide", "safety", "Preserve state", "Across upgrades."])?;
    b.json(&["send", "safety", "Retained"])?;
    let tx = interrupt(&b)?;
    let config = fs::read(b.home.join("config.yaml"))?;
    let marker = fs::read(b.home.join("machine.json"))?;
    let policy = "# operator comment\nv: 1\napprovals:\n  inboundWork: remote\n";
    fs::write(b.home.join("policy.yaml"), policy)?;
    let reject = b.root.join("offline");
    executable(
        &reject,
        r#"#!/bin/sh
case " $* " in
  *" push "*" main:main "*) echo 'fatal: fixture transport outage' >&2; exit 1 ;;
  *" push "*) echo 'fatal: could not read from remote repository.' >&2; exit 1 ;;
esac
exec git "$@"
"#,
    )?;
    let offline_profile = invoke(
        b.command().env("KOMNET_GIT", &reject).args([
            "--direct",
            "profile",
            "update",
            "--role",
            "Offline profile",
        ]),
        1,
    )?;
    ensure!(
        String::from_utf8_lossy(&offline_profile.stderr).contains("fixture transport outage"),
        "did not exercise a failed record push: {}",
        String::from_utf8_lossy(&offline_profile.stderr)
    );
    let profile = b.git(&b.dir().join("net"), &["rev-parse", "HEAD"])?;
    ensure!(
        profile != b.remote(&["rev-parse", "main"])?,
        "record commit published before upgrade"
    );
    let out = invoke(
        b.command().env("KOMNET_GIT", &reject).args([
            "--direct",
            "--json",
            "send",
            "safety",
            "Queued across upgrade",
            "--mention",
            "alice",
        ]),
        0,
    )?;
    let sent: V = serde_json::from_slice(&out.stdout)?;
    ensure!(sent["delivery"] == "queued", "outage did not queue: {sent}");
    let head = b.git(&b.dir().join("rooms/safety"), &["rev-parse", "HEAD"])?;
    ensure!(
        head != b.remote(&["rev-parse", "room/safety"])?,
        "offline commit escaped fixture"
    );
    let new = b.switch(candidate);
    new.sync()?;
    new.remote(&["merge-base", "--is-ancestor", head.trim(), "room/safety"])?;
    new.remote(&["merge-base", "--is-ancestor", profile.trim(), "main"])?;
    ensure!(
        new.show("main", "rooms/komnet/profiles/bob.md")?
            .contains("Offline profile"),
        "lost profile update"
    );
    check_home(&new, &done, &pending, &approvals, &tasks, &reviews)?;
    complete(&new, &tx)?;
    let reply = new.json(&["send", "safety", "After upgrade", "--mention", "alice"])?;
    let after = a.json(&["sync"])?;
    let deleted = after["anomalies"]
        .as_array()
        .context("missing anomaly list")?;
    ensure!(
        !deleted.is_empty()
            && deleted.iter().all(|d| d["status"] == "deleted"
                && d["path"].as_str().is_some_and(|p| tx["message_ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|id| id
                        .as_str()
                        .is_some_and(|id| p.ends_with(&format!("{}.md", &id[16..])))))),
        "unexpected post-prune report: {after}"
    );
    ensure!(
        after["unreadable"] == json!([]) && after["unverified"] == json!([]),
        "post-prune sync errors: {after}"
    );
    let inbox = a.json(&["inbox"])?;
    for msg in [sent, reply] {
        ensure!(
            inbox["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["id"] == msg["id"])
                .count()
                == 1,
            "missing or duplicate arrival: {msg}"
        );
    }
    b.sync()?;
    check_home(&b, &done, &pending, &approvals, &tasks, &reviews)?;
    ensure!(
        fs::read(b.home.join("config.yaml"))? == config
            && fs::read(b.home.join("machine.json"))? == marker
            && fs::read_to_string(b.home.join("policy.yaml"))? == policy,
        "local identity or policy changed"
    );
    Ok(())
}

pub(super) fn rejoin(old: &Path, candidate: &Path) -> Result<()> {
    let Pair { a, b, _root } = Pair::new(old, old)?;
    let first = a.json(&["send", "safety", "Handled", "--mention", "bob"])?;
    b.sync()?;
    let id = field(&first, "id")?;
    b.checked(&["inbox", "complete", id])?;
    let done = b.json(&["inbox", "--processed"])?["items"].clone();
    ensure!(done[0]["id"] == id, "reference item missing");

    let new = b.switch(candidate);
    new.checked(&["room", "leave", "safety"])?;
    ensure!(
        b.json(&["inbox", "--processed"])?["items"] == json!([]),
        "unsubscribed room visible on rollback"
    );
    new.checked(&["room", "join", "safety"])?;
    new.sync()?;
    ensure!(
        b.json(&["inbox"])?["items"] == json!([])
            && b.json(&["inbox", "--processed"])?["items"] == done,
        "lost completion on rollback"
    );
    b.checked(&["inbox", "reopen", id])?;
    ensure!(new.json(&["inbox"])?["items"][0]["id"] == id, "lost reopen");
    Ok(())
}

pub(super) fn budget(left: &Path, right: &Path) -> Result<()> {
    let Pair { a, b, _root } = Pair::new(left, right)?;
    let tree = a.dir().join("net");
    let path = "rooms/safety/room.yaml";
    a.git(&tree, &["pull", "--ff-only", "origin", "main"])?;
    let mut room: V = serde_yaml::from_str(&fs::read_to_string(tree.join(path))?)?;
    ensure!(room["policy"]["reply_budget"] == 12, "wrong room default");
    room["policy"]["reply_budget"] = json!(3);
    fs::write(tree.join(path), serde_yaml::to_string(&room)?)?;
    a.git(&tree, &["commit", "-m", "fixture budget", "--", path])?;
    a.git(&tree, &["push", "origin", "main:main"])?;
    let req = a.json(&[
        "review",
        "request",
        "safety",
        "Assess the change.",
        "--reviewer",
        "bob",
        "--repo",
        "github.com/example/demo",
        "--base",
        &"1".repeat(40),
        "--head",
        &"2".repeat(40),
    ])?;
    let review = field(&req["review"], "id")?;
    for (client, state, text) in [
        (&b, "reported", "Ordering needs a decision."),
        (&a, "discussing", "Shall we sort?"),
        (&b, "discussing", "Ascending by ID."),
    ] {
        client.sync()?;
        client.checked(&["review", "update", "safety", review, state, text])?;
    }
    let head = a.remote(&["rev-parse", "room/safety"])?;
    for client in [&a, &b] {
        client.sync()?;
        let err = client.fail(
            &[
                "review",
                "update",
                "safety",
                review,
                "discussing",
                "One too many.",
            ],
            1,
        )?;
        ensure!(
            err.contains("reply budget"),
            "did not locally refuse: {err}"
        );
        ensure!(
            client.remote(&["rev-parse", "room/safety"])? == head,
            "refusal wrote to the network"
        );
        let list = client.json(&["review", "list", "safety"])?;
        ensure!(
            list[0]["review"]["state"] == "discussing",
            "unintended escalation"
        );
    }
    let task = a.json(&[
        "task",
        "create",
        "safety",
        "An active task.",
        "--target",
        "bob",
        "--title",
        "Keep context",
    ])?;
    let mut id = field(&task, "id")?.to_owned();
    for client in [&b, &a, &b] {
        client.sync()?;
        let message = client.json(&["send", "safety", "Task reply", "--reply-to", &id])?;
        ensure!(
            message["thread"] == task["thread"],
            "active task thread drift"
        );
        id = field(&message, "id")?.to_owned();
    }
    let ordinary = a.json(&["ask", "safety", "Which order?", "--mention", "bob"])?;
    b.sync()?;
    let answer = b.json(&["answer", field(&ordinary, "id")?, "Descending"])?;
    let id = field(&answer, "id")?;
    a.sync()?;
    let err = a.fail(&["send", "safety", "Beyond budget", "--reply-to", id], 1)?;
    ensure!(
        err.contains("reply budget"),
        "missing ordinary budget refusal"
    );
    streams::relay(&a, id)?;
    b.sync()?;
    let resumed = b.json(&["send", "safety", "Resumed", "--reply-to", id])?;
    ensure!(
        resumed["thread"] == ordinary["thread"] && resumed["needs"] == "none",
        "human reply did not reset the same thread"
    );
    Ok(())
}

pub(super) fn nested_network(old: &Path, candidate: &Path) -> Result<()> {
    let Pair { a, _root, .. } = Pair::new(old, candidate)?;
    a.git(
        &a.root,
        &["init", "--bare", "--initial-branch=main", "nested.git"],
    )?;
    a.checked(&[
        "init",
        "--agent",
        "alice",
        "--network",
        "org/team",
        "--repo",
        a.root.join("nested.git").to_str().unwrap(),
    ])?;
    let path = a.home.join("config.yaml");
    let original = fs::read(&path)?;
    let new = a.switch(candidate);
    for id in ["org/team", "acme"] {
        let command = ["--network", id, "status"];
        // Each direct status syncs before returning and records its own clock.
        let status = |client: &Client| -> Result<V> {
            let mut value = client.json(&command)?;
            ensure!(value["networkId"] == id && value["agentId"] == "alice");
            chrono::DateTime::parse_from_rfc3339(field(&value, "lastSyncAt")?)?;
            ensure!(value["health"]["lastSyncAt"] == value["lastSyncAt"]);
            ensure!(value["health"]["ageSeconds"].is_u64() && value["health"]["degraded"] == false);
            value["lastSyncAt"] = V::Null;
            value["health"]["lastSyncAt"] = V::Null;
            value["health"]["ageSeconds"] = V::Null;
            Ok(value)
        };
        let expected = status(&a)?;
        let actual = status(&new)?;
        ensure!(
            actual == expected,
            "changed status for {id}: {expected} -> {actual}"
        );
        new.checked(&["--network", id, "sync"])?;
        let rollback = status(&a)?;
        ensure!(
            rollback == expected,
            "rollback failed for {id}: {expected} -> {rollback}"
        );
    }
    ensure!(fs::read(path)? == original, "upgrade changed configuration");
    Ok(())
}

pub(super) fn interrupted_read(candidate: &Path) -> Result<()> {
    let Pair { a, b, _root } = Pair::new(candidate, candidate)?;
    a.checked(&["room", "create", "alpha"])?;
    b.checked(&["room", "join", "alpha"])?;
    b.sync()?;
    // The failed read occurs in the second room. The first room must still
    // be reported to the daemon after retry, so its notification is not lost.
    let first = a.json(&["ask", "alpha", "First question", "--mention", "bob"])?;
    let first_id = field(&first, "id")?;
    let question = a.json(&["ask", "safety", "Please retry", "--mention", "bob"])?;
    let id = field(&question, "id")?;
    let git = b.root.join("read-once");
    executable(
        &git,
        r#"#!/bin/sh
case " $* " in
  *" show "*":rooms/safety/msg/"*)
    if mkdir "$KOMNET_HOME/fault" 2>/dev/null; then
      echo 'interrupted fixture read' >&2
      exit 128
    fi ;;
esac
exec git "$@"
"#,
    )?;
    let sync = || {
        let mut cmd = b.command();
        cmd.env("KOMNET_GIT", &git)
            .args(["--direct", "--json", "sync"]);
        cmd
    };
    let failed = sync().output()?;
    ensure!(b.home.join("fault").is_dir(), "Git fault never triggered");
    // Now all blobs are readable, but the Markdown inbox cannot be staged.
    // The failed call must still leave the report available for the next poll.
    let staging = b.home.join("inbox/bob");
    let saved = b.home.join("saved-inbox");
    fs::rename(&staging, &saved)?;
    fs::write(&staging, "blocked")?;
    let blocked = sync().output()?;
    ensure!(!blocked.status.success(), "ignored a failed inbox write");
    fs::remove_file(&staging)?;
    fs::rename(&saved, &staging)?;
    let retry: V = serde_json::from_slice(&invoke(&mut sync(), 0)?.stdout)?;
    ensure!(
        retry["delivered"] == 2 && retry["unreadable"] == json!([]),
        "retry lost the valid message: {retry}"
    );
    ensure!(
        !failed.status.success()
            && String::from_utf8_lossy(&failed.stderr).contains("interrupted fixture read"),
        "failed read was not reported"
    );
    for (room, message) in [("alpha", first_id), ("safety", id)] {
        ensure!(staging.join(format!("{room}--{message}.md")).is_file());
    }
    ensure!(b.json(&["sync"])?["delivered"] == 0, "delivered twice");
    let inbox = b.json(&["inbox"])?;
    ensure!(
        inbox["items"]
            .as_array()
            .is_some_and(|items| items.len() == 2
                && items.iter().any(|item| item["id"] == id)
                && items.iter().any(|item| item["id"] == first_id)),
        "expected both original questions: {inbox}"
    );
    Ok(())
}
