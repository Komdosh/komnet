//! Render the public package contract at pack time. Runtime implementations
//! stay in the native module. The fragments adapt values specific to JavaScript.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
};

#[derive(Deserialize)]
struct Definition {
    kind: String,
    name: String,
    #[serde(default)]
    signature: String,
    members: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct Contract {
    constants: BTreeMap<String, Value>,
    symbols: Vec<String>,
    imports: BTreeMap<String, Vec<String>>,
    references: BTreeMap<String, Vec<String>>,
    definitions: Vec<Definition>,
    values: Vec<String>,
    types: Vec<String>,
}
impl Contract {
    fn render(&self, version: &str) -> Result<String> {
        let mut out = String::new();
        for (verb, items) in [("import", &self.imports), ("export", &self.references)] {
            for (module, names) in items {
                writeln!(out, "{verb} {{ {} }} from '{module}';", names.join(", "))?;
            }
        }
        for item in &self.definitions {
            let name = &item.name;
            let sig = &item.signature;
            match item.kind.as_str() {
                "interface" | "class" => {
                    let kind = if item.kind == "interface" {
                        "interface"
                    } else {
                        "declare class"
                    };
                    writeln!(out, "{kind} {name} {sig} {{")?;
                    for member in item.members.as_ref().context("missing members")? {
                        writeln!(out, "  {member};")?;
                    }
                    writeln!(out, "}}")?;
                }
                "type" => writeln!(out, "type {name} {sig};")?,
                "function" | "const" => writeln!(out, "declare {} {name}{sig};", item.kind)?,
                kind => bail!("unknown definition kind {kind}"),
            }
        }
        for (modifier, items) in [("", &self.values), ("type ", &self.types)] {
            if !items.is_empty() {
                writeln!(out, "export {modifier}{{ {} }};", items.join(", "))?;
            }
        }
        Ok(out.replace("@VERSION@", version))
    }
}
pub fn generate(lib: &str, version: &str) -> Result<(String, String)> {
    let path = format!("crates/node/exports/{lib}.json");
    let schema: Contract = serde_json::from_slice(&fs::read(&path).with_context(|| path.clone())?)?;
    let mut js = fs::read_to_string("crates/node/interop/call.inc")?.replace("@LIB@", lib);
    let mut names = BTreeSet::new();
    for (name, value) in &schema.constants {
        ensure!(names.insert(name), "duplicate export {name}");
        writeln!(
            js,
            "export const {name} = {};",
            value.to_string().replace("@VERSION@", version)
        )?;
    }
    for name in &schema.symbols {
        ensure!(names.insert(name), "duplicate export {name}");
    }
    if lib == "core" {
        for file in ["git", "state", "network"] {
            js.push_str(&fs::read_to_string(format!(
                "crates/node/interop/{file}.inc"
            ))?);
            js.push('\n');
        }
    }
    js.push_str(&fs::read_to_string(format!(
        "crates/node/interop/{lib}.inc"
    ))?);
    ensure!(!schema.symbols.is_empty(), "no runtime symbols");
    writeln!(
        js,
        "\nfor (const [name, value] of Object.entries({{ {} }})) {{\n  if (typeof value !== 'function') throw new Error('Missing native API ' + name);\n}}",
        schema.symbols.join(", ")
    )?;
    Ok((js, schema.render(version)?))
}
