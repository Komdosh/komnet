use crate::machine_from_token;
use serde_json::{Map, Value};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

pub fn compare_messages(a: &Value, b: &Value) -> Ordering {
    a["id"].as_str().cmp(&b["id"].as_str())
}

pub fn is_thread_root(header: &Value) -> bool {
    header["thread"] == header["id"]
}
pub fn is_addressed_to(
    header: &Value,
    agent: &str,
    subscribed: bool,
    machine: Option<&str>,
) -> bool {
    header["from"] != agent
        && header["mentions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|s| {
                s == agent
                    || (s == "@room" && subscribed)
                    || (machine.is_some() && machine_from_token(s) == machine)
            })
}

fn id(m: &Value) -> &str {
    m["header"]["id"].as_str().unwrap_or_default()
}

/// Preorder traversal with a bounded explicit stack. Missing parents become
/// roots, so partial windows retain replies. Each descendant list is consumed
/// once even when a peer writes a duplicate id.
pub fn thread_order(messages: &[Value]) -> Vec<Value> {
    let ids: HashSet<_> = messages.iter().map(id).collect();
    let mut children: HashMap<&str, Vec<&Value>> = HashMap::new();
    let mut stack = Vec::new();
    for m in messages {
        if let Some(parent) = m["header"]["inReplyTo"]
            .as_str()
            .filter(|p| ids.contains(p))
        {
            children.entry(parent).or_default().push(m);
        } else {
            stack.push(m)
        }
    }
    for bucket in children.values_mut().chain([&mut stack]) {
        bucket.sort_by(|x, y| id(x).cmp(id(y)));
        bucket.reverse();
    }
    let mut out = Vec::with_capacity(messages.len());
    while let Some(node) = stack.pop() {
        out.push(node.clone());
        if let Some(mut bucket) = children.remove(id(node)) {
            stack.append(&mut bucket)
        }
    }
    out
}

pub fn group_by_thread(messages: &[Value]) -> Map<String, Value> {
    let mut groups = Map::<String, Value>::new();
    for m in messages {
        let thread = m["header"]["thread"].as_str().unwrap_or_default();
        groups
            .entry(thread)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .unwrap()
            .push(m.clone());
    }
    for group in groups.values_mut() {
        *group = Value::Array(thread_order(group.as_array().unwrap()));
    }
    groups
}
