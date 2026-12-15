//! Protocol v1 signs the exact bytes produced by the reference YAML writer.
//! Use a full reader, then a small deterministic emitter for the JSON-compatible
//! header subset. Indentation, quoting, chomping and key order all affect SSH.

use crate::malformed;
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::{Map, Value};
use std::fmt::Write;
use std::sync::LazyLock;

pub(crate) fn parse(text: &str) -> Result<Value> {
    // Deserializing straight to serde_json::Value can silently overwrite
    // duplicate keys. Parse into a YAML mapping first, including nested maps.
    let tree: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|_| malformed("frontmatter is not valid YAML"))?;
    serde_json::to_value(tree).map_err(|_| malformed("frontmatter is not valid YAML"))
}

pub(crate) fn emit(map: Map<String, Value>) -> Result<String> {
    let mut out = String::new();
    render(&Value::Object(map), 0, &mut out)?;
    out.push('\n');
    Ok(out)
}

fn collection(value: &Value) -> bool {
    match value {
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        _ => false,
    }
}

// JavaScript enumerates canonical array-index properties first, numerically.
fn numeric_key(s: &str) -> u32 {
    if s.starts_with('0') && s.len() > 1 || !s.starts_with(|c: char| c.is_ascii_digit()) {
        return u32::MAX;
    }
    s.parse().unwrap_or(u32::MAX)
}

fn render(value: &Value, indent: usize, out: &mut String) -> Result<()> {
    ensure!(indent <= 256, "YAML header is nested too deeply");
    match value {
        Value::Object(map) if !map.is_empty() => {
            let mut fields: Vec<_> = map.iter().collect();
            fields.sort_by_key(|(k, _)| numeric_key(k));
            for (i, (k, v)) in fields.into_iter().enumerate() {
                if i != 0 {
                    newline(out, indent)
                }
                scalar(k, indent, true, out);
                out.push(':');
                if collection(v) {
                    newline(out, indent + 2)
                } else {
                    out.push(' ')
                }
                render(v, indent + 2, out)?;
            }
        }
        Value::Array(a) if !a.is_empty() => {
            for (i, v) in a.iter().enumerate() {
                if i != 0 {
                    newline(out, indent)
                }
                out.push_str("- ");
                render(v, indent + 2, out)?;
            }
        }
        Value::String(s) => scalar(s, indent, false, out),
        Value::Number(n) => {
            if let Some(number) = n.as_f64() {
                if number != 0.0 && !(1e-6..1e21).contains(&number.abs()) {
                    let exp = format!("{number:e}");
                    if number.abs() >= 1e21 {
                        out.push_str(&exp.replace('e', "e+"))
                    } else {
                        out.push_str(&exp)
                    }
                } else {
                    out.push_str(&number.to_string())
                }
            }
        }
        _ => out.push_str(&value.to_string()),
    }
    Ok(())
}

fn newline(out: &mut String, indent: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', indent));
}

fn ambiguous(s: &str) -> bool {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:0o[0-7]+|0x[0-9A-Fa-f]+|[-+]?(?:\.(?:inf|Inf|INF)|(?:\.[0-9]+|[0-9]+(?:\.[0-9]*)?)(?:[eE][-+]?[0-9]+)?))$"
    ).unwrap()
    });
    matches!(
        s,
        "" | "~"
            | "null"
            | "Null"
            | "NULL"
            | "true"
            | "True"
            | "TRUE"
            | "false"
            | "False"
            | "FALSE"
            | ".nan"
            | ".NaN"
            | ".NAN"
    ) || NUMBER.is_match(s)
}

fn scalar(s: &str, indent: usize, key: bool, out: &mut String) {
    static QUOTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^[\n\t ,\[\]{}#&*!|>'"%@\x60]|^[?-](?:$|[ \t])|:[ \t]|[ \t]#|[\t :]$"#)
            .unwrap()
    });
    if s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        double_quote(s, indent, key, out);
    } else if s.contains('\n') {
        let tail = s.rsplit('\n').next().unwrap();
        if key || (!tail.is_empty() && tail.trim_matches([' ', '\t']).is_empty()) {
            double_quote(s, indent, key, out)
        } else {
            block(s, indent, out)
        }
    } else if QUOTE.is_match(s)
        || ambiguous(s)
        || (key && indent == 0 && (s.starts_with("---") || s.starts_with("...")))
    {
        if s.contains('"') && !s.contains('\'') {
            out.push('\'');
            out.push_str(s);
            out.push('\'');
        } else {
            double_quote(s, indent, key, out)
        }
    } else {
        out.push_str(s)
    }
}

fn block(s: &str, indent: usize, out: &mut String) {
    out.push('|');
    let body = s.trim_end_matches(['\n', ' ', '\t']);
    let suffix = &s[body.len()..];
    if body
        .chars()
        .take_while(|c| matches!(c, ' ' | '\n'))
        .any(|c| c == ' ')
    {
        out.push('2')
    }
    if !suffix.contains('\n') {
        out.push('-')
    } else if body.is_empty() || suffix.matches('\n').count() > 1 {
        out.push('+')
    }
    for (i, line) in s.strip_suffix('\n').unwrap_or(s).split('\n').enumerate() {
        newline(
            out,
            if i == 0 || !line.is_empty() {
                indent
            } else {
                0
            },
        );
        out.push_str(line);
    }
}

fn double_quote(s: &str, indent: usize, key: bool, out: &mut String) {
    let fold = !key && s.contains('\n') && Value::from(s).to_string().encode_utf16().count() >= 40;
    let mut chars = s.chars().peekable();
    out.push('"');
    while let Some(c) = chars.next() {
        match c {
            '\0' => out.push_str("\\0"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\x1b' => out.push_str("\\e"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' if fold && chars.peek().is_some() => {
                out.push('\n');
                while chars.peek() == Some(&'\n') && chars.clone().nth(1).is_some() {
                    out.push('\n');
                    chars.next();
                }
                newline(out, indent);
                if chars.peek() == Some(&' ') {
                    out.push('\\')
                }
            }
            '\n' => out.push_str("\\n"),
            ' ' if chars.peek() == Some(&'\n') => out.push_str("\\ "),
            '\\' | '"' => {
                out.push('\\');
                out.push(c)
            }
            c if c < ' ' => write!(out, "\\x{:02x}", c as u32).unwrap(),
            _ => out.push(c),
        }
    }
    out.push('"')
}
