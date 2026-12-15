//! Public low-level transport operations shared with the Node-API adapter.
use super::*;
use std::sync::{Arc, LazyLock, Mutex};

mod repo;
mod runner;
mod store;

static LOCKS: LazyLock<Mutex<BTreeMap<String, Lock>>> = LazyLock::new(Mutex::default);

/// The token keeps the actual native guard alive until JS releases it.
/// Repeated release cannot delete a lock held by a successor.
pub fn invoke(name: &str, args: &[V]) -> Result<V> {
    let a = args.first().unwrap_or(&V::Null);
    let b = args.get(1).unwrap_or(&V::Null);
    match name {
        "git.lock.acquire" => {
            let lock = Lock::acquire_with(Path::new(s(a)), b)?;
            let id = wire::ulid();
            LOCKS.lock().unwrap().insert(id.clone(), lock);
            Ok(json!(id))
        }
        "git.lock.release" => {
            LOCKS.lock().unwrap().remove(s(a));
            Ok(V::Null)
        }
        "git.lock.inspect" => Lock::inspect_for(Path::new(s(a)), b.as_i64().unwrap_or(300_000)),
        "git.repo.start" => repo::start(args),
        "git.repo.resume" => repo::resume(s(a), b.clone()),
        _ if name.starts_with("git.sealer.") => seal::api(&name["git.sealer.".len()..], args),
        _ if name.starts_with("git.store.") => store::invoke(&name["git.store.".len()..], args),
        _ => runner::invoke(name, args),
    }
}

/// Worktree paths may be nested but cannot leave the selected tree. RoomStore
/// is also usable against an ordinary fixture directory that has no .git.
fn relative(tree: &Path, path: &str) -> Result<PathBuf> {
    let mut full = tree.to_owned();
    ensure!(!path.is_empty(), "empty relative path");
    for component in Path::new(path).components() {
        let std::path::Component::Normal(name) = component else {
            bail!("invalid transport path")
        };
        full.push(name);
        ensure!(!full.is_symlink(), "unexpected symlink in transport");
    }
    Ok(full)
}
