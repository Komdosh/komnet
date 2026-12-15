use super::*;

fn list(tree: &Path, root: &str) -> Result<Vec<String>> {
    let mut stack = vec![relative(tree, root)?];
    let mut paths = Vec::new();
    while let Some(dir) = stack.pop() {
        for file in entries(&dir)? {
            if file.is_dir() {
                stack.push(file);
            } else if file.is_file()
                && let Some(rel) = transport::git_relative(tree, &file)?
                && wire::is_message_path(&rel)
            {
                paths.push(rel.into_owned());
            }
        }
    }
    paths.sort();
    Ok(paths)
}

fn read(tree: &Path, path: &str) -> Result<V> {
    let text = fs::read_to_string(relative(tree, path)?)?;
    wire::parse_message_at(&text, path)
}

pub(super) fn invoke(method: &str, args: &[V]) -> Result<V> {
    let tree = Path::new(s(args.first().context("missing worktree")?));
    let room = s(args.get(1).context("missing room")?);
    let value = args.get(2).unwrap_or(&V::Null);
    let root = format!("{}/msg", wire::room_dir(room)?);
    match method {
        "messageRoot" => Ok(json!(root)),
        "listMessagePaths" => Ok(json!(list(tree, &root)?)),
        "readMessageAt" => read(tree, s(value)),
        "readAll" => {
            let mut messages = vec![];
            let mut errors = vec![];
            for path in list(tree, &root)? {
                match read(tree, &path) {
                    Ok(message) => messages.push(message),
                    Err(e) if value == true => {
                        let code = error_code(&e);
                        let version = e
                            .downcast_ref::<wire::ProtocolError>()
                            .and_then(|e| e.version);
                        errors.push(json!({"path":path,"code":code,"version":version,"message":e.to_string()}))
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(json!({"messages":wire::thread_order(&messages),"errors":errors}))
        }
        "writeMessage" => {
            let path = wire::message_path(&value["header"])?;
            let data = wire::serialize_message(value)?;
            let dest = relative(tree, &path)?;
            fs::create_dir_all(dest.parent().context("missing message parent")?)?;
            let mut out = fs::File::create_new(&dest).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    anyhow::Error::from(Failure(
                        "EEXIST",
                        format!("EEXIST: file already exists, open '{}'", dest.display()),
                    ))
                } else {
                    e.into()
                }
            })?;
            if let Err(e) = out.write_all(data.as_bytes()) {
                let _ = fs::remove_file(dest);
                return Err(e.into());
            }
            Ok(json!(path))
        }
        _ => bail!("unknown room store method {method}"),
    }
}
