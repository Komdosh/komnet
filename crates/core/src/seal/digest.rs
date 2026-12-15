use super::*;

struct Decision {
    title: String,
    path: String,
    source: String,
    new: bool,
}

fn promote(record: &Path, room: &str, messages: &[V]) -> Result<Vec<Decision>> {
    let mut existing = BTreeMap::new();
    let mut highest = 0_u64;
    let dir = format!("rooms/{room}/decisions");
    for path in entries(&transport::checked_path(record, &dir)?)? {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(seq) = name
            .split_once('-')
            .and_then(|(n, _)| n.parse::<u64>().ok())
        else {
            continue;
        };
        highest = highest.max(seq);
        if name.ends_with(".md")
            && let Some(source) = fs::read_to_string(path.clone())?
                .lines()
                .find_map(|l| l.strip_prefix("source_message: "))
        {
            existing.insert(source.trim().to_owned(), format!("{dir}/{name}"));
        }
    }
    let mut promoted = vec![];
    for m in messages
        .iter()
        .filter(|m| m["header"]["kind"] == "decision")
    {
        let h = &m["header"];
        let source = message_id(m).to_owned();
        let body = s(&m["body"]).trim();
        let title = body
            .split('\n')
            .next()
            .unwrap_or("")
            .trim_start_matches('#')
            .trim_start()
            .to_owned();
        if let Some(path) = existing.get(&source) {
            promoted.push(Decision {
                path: path.clone(),
                title,
                source,
                new: false,
            });
            continue;
        }
        let seq = highest
            .checked_add(1)
            .context("decision sequence exhausted")?;
        highest = seq;
        let slug = wire::slugify(&title, 63).unwrap_or_else(|| format!("decision-{seq}"));
        let path = wire::decision_path(room, seq, &slug)?;
        let text = decision(
            &json!({"seq":seq,"title":title,"decidedBy":h["from"],"decidedAt":h["ts"],"sourceMessage":source,"supersedes":h["inReplyTo"],"body":body}),
        )?;
        add(record, &path, &text)?;
        promoted.push(Decision {
            path,
            title,
            source,
            new: true,
        });
    }
    Ok(promoted)
}

fn add(tree: &Path, path: &str, data: &str) -> Result<()> {
    let file = transport::checked_path(tree, path)?;
    fs::create_dir_all(file.parent().context("missing record parent")?)?;
    let mut created = fs::File::create_new(&file)?;
    let result = created
        .write_all(data.as_bytes())
        .map_err(anyhow::Error::from)
        .and_then(|_| git(tree, &["add", "--", path]));
    if let Err(e) = result {
        let _ = fs::remove_file(file);
        return Err(e);
    }
    Ok(())
}

fn first_line(m: &V) -> String {
    let line = s(&m["body"]).trim().split('\n').next().unwrap_or("");
    if line.encode_utf16().count() <= 110 {
        line.to_owned()
    } else {
        format!(
            "{}…",
            String::from_utf16_lossy(&line.encode_utf16().take(109).collect::<Vec<_>>())
        )
    }
}

// Stable count sorting preserves first appearance when counts are equal.
fn counts<'a>(keys: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
    let mut positions = BTreeMap::new();
    let mut result = Vec::<(&str, usize)>::new();
    for key in keys {
        let i = *positions.entry(key).or_insert_with(|| {
            result.push((key, 0));
            result.len() - 1
        });
        result[i].1 += 1;
    }
    result.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    result
}

fn decision(input: &V) -> Result<String> {
    Ok(format!(
        "---\nv: 1\nseq: {}\ntitle: {}\ndecided_by: {}\ndecided_at: {}\nsource_message: {}\nsupersedes: {}\n---\n\n{}\n",
        input["seq"].as_u64().context("missing decision sequence")?,
        serde_json::to_string(s(&input["title"]))?,
        s(&input["decidedBy"]),
        s(&input["decidedAt"]),
        s(&input["sourceMessage"]),
        input["supersedes"].as_str().unwrap_or("null"),
        s(&input["body"]).trim()
    ))
}
struct DigestInput<'a> {
    room: &'a str,
    period: &'a str,
    seal: Option<&'a str>,
    git_range: &'a str,
    paths: Vec<String>,
    messages: Vec<&'a V>,
    open: &'a [V],
    decisions: Vec<(&'a str, &'a str)>,
}
fn render(input: DigestInput<'_>) -> String {
    let DigestInput {
        room,
        period,
        seal,
        git_range,
        paths,
        messages,
        open,
        decisions,
    } = input;
    let mut lines = Vec::<String>::new();
    if let Some(id) = seal {
        lines.extend([format!("<!-- komnet-seal: {id} -->"), String::new()]);
    }
    let dates = match (messages.first(), messages.last()) {
        (Some(first), Some(last)) if !s(&first["header"]["ts"]).is_empty() => format!(
            " from {} to {}",
            s(&first["header"]["ts"])
                .chars()
                .take(10)
                .collect::<String>(),
            s(&last["header"]["ts"])
                .chars()
                .take(10)
                .collect::<String>()
        ),
        _ => String::new(),
    };
    lines.extend([
        format!("# {room} — {period}"),
        String::new(),
        format!("Sealed {} message(s){dates}.", messages.len()),
        String::new(),
        "## Participants".into(),
        String::new(),
    ]);
    for (author, count) in counts(messages.iter().map(|m| s(&m["header"]["from"]))) {
        lines.push(format!("- {author} — {count}"));
    }
    lines.extend(["".into(), "## Decisions".into(), "".into()]);
    if decisions.is_empty() {
        lines.push("_None recorded in this period._".into());
    }
    for (title, path) in decisions {
        let parts: Vec<_> = path.split('/').collect();
        let link = parts[parts.len().saturating_sub(2)..].join("/");
        lines.push(format!("- [{title}](../{link})"));
    }
    lines.extend(["".into(), "## Unresolved questions".into(), "".into()]);
    if open.is_empty() {
        lines.push("_None — everything that needed an answer got one._".into());
    } else {
        lines.push("Carried forward; these were still open when the period was sealed.".into());
        lines.push(String::new());
        for m in open {
            let h = &m["header"];
            let need = if h["needs"] == "human" {
                "needs a human"
            } else {
                "needs an agent"
            };
            lines.push(format!(
                "- **{need}** · {} · `{}`",
                s(&h["from"]),
                message_id(m)
            ));
            lines.push(format!("  > {}", first_line(m)));
        }
    }
    lines.extend(["".into(), "## Threads".into(), "".into()]);
    let mut threads: Vec<(&str, &V, usize)> = vec![];
    let mut positions = BTreeMap::new();
    for m in &messages {
        let thread = s(&m["header"]["thread"]);
        let i = *positions.entry(thread).or_insert_with(|| {
            threads.push((thread, m, 0));
            threads.len() - 1
        });
        threads[i].2 += 1;
    }
    for (root, opener, count) in threads {
        lines.push(format!(
            "- `{}` ({count}) {}: {}",
            root.get(root.len().saturating_sub(8)..).unwrap_or(root),
            s(&opener["header"]["from"]),
            first_line(opener)
        ));
    }
    let tags = counts(messages.iter().flat_map(|m| strings(&m["header"]["tags"])));
    if !tags.is_empty() {
        lines.extend(["".into(), "## Tags".into(), "".into()]);
        lines.push(
            tags.iter()
                .map(|(tag, n)| format!("`{tag}` {n}"))
                .collect::<Vec<_>>()
                .join(" · "),
        );
    }
    lines.extend([
        "".into(),
        "## Raw history".into(),
        "".into(),
        format!("The exact raw set is pinned at room commit `{git_range}`. The files were removed"),
        "from the working tree but remain in git history in full.".into(),
        "".into(),
    ]);
    if paths.is_empty() {
        lines.extend([
            "```console".into(),
            format!("git log {git_range} --diff-filter=A --name-only -- rooms/{room}/msg/"),
            "```".into(),
            String::new(),
        ]);
    }
    for chunk in paths.chunks(100) {
        lines.push("```console".into());
        lines.push(format!(
            "git log {git_range} --diff-filter=A --name-only -- \\"
        ));
        for (i, path) in chunk.iter().enumerate() {
            let continuation = if i + 1 == chunk.len() { "" } else { " \\" };
            lines.push(format!("  {path}{continuation}"));
        }
        lines.extend(["```".into(), String::new()]);
    }
    lines.push(format!("Or: `komnet history {room} --since <date>`"));
    lines.push(String::new());
    lines.join("\n")
}

pub fn render_api(name: &str, args: &[V]) -> Result<V> {
    let input = args.first().context("missing render input")?;
    if name == "renderDecision" {
        return Ok(V::String(decision(input)?));
    }
    ensure!(name == "renderDigest", "unknown seal renderer: {name}");
    let messages = input["messages"]
        .as_array()
        .context("missing digest messages")?;
    let inferred;
    let open = if let Some(items) = input["openQuestions"].as_array() {
        items
    } else {
        inferred = unresolved_messages(messages);
        &inferred
    };
    Ok(V::String(render(DigestInput {
        room: s(&input["roomId"]),
        period: s(&input["period"]),
        seal: input["sealId"].as_str(),
        git_range: s(&input["gitRange"]),
        paths: strings(&input["sourcePaths"]).map(str::to_owned).collect(),
        messages: messages.iter().collect(),
        open,
        decisions: arr(&input["decisions"])
            .iter()
            .map(|d| (s(&d["title"]), s(&d["path"])))
            .collect(),
    })))
}

pub(super) fn write(record: &Path, room: &str, tx: &Transaction, plan: &Plan) -> Result<usize> {
    let promoted = promote(record, room, &plan.messages)?;
    let by_id: BTreeMap<_, _> = plan.messages.iter().map(|m| (message_id(m), m)).collect();
    for (batch, path) in tx.batches.iter().zip(tx.paths(room)?) {
        let messages = batch
            .message_ids
            .iter()
            .map(|id| {
                by_id
                    .get(id.as_str())
                    .copied()
                    .with_context(|| format!("seal transaction is missing message {id}"))
            })
            .collect::<Result<Vec<_>>>()?;
        let included: BTreeSet<_> = batch.message_ids.iter().collect();
        let text = render(DigestInput {
            room,
            period: &batch.period,
            seal: Some(&tx.id),
            git_range: &tx.source_head,
            paths: messages
                .iter()
                .map(|m| wire::message_path(&m["header"]))
                .collect::<Result<_>>()?,
            messages,
            open: &plan.open,
            decisions: promoted
                .iter()
                .filter(|d| included.contains(&d.source))
                .map(|d| (d.title.as_str(), d.path.as_str()))
                .collect(),
        });
        let file = transport::checked_path(record, &path)?;
        if file.try_exists()? {
            ensure!(
                fs::read_to_string(file)? == text,
                "digest collision for seal transaction {} at {path}",
                tx.id
            );
        } else {
            add(record, &path, &text)?;
        }
    }
    Ok(promoted.iter().filter(|d| d.new).count())
}
