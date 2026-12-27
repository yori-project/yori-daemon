//! A name alone never proves that an existing server belongs to Yori.

use super::{Action, Setup, files::Edit, guard};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, value};

const ENV: [&str; 2] = ["YORI_TERMINAL_TOKEN", "YORI_HOME"];
const FOREIGN: Edit = Edit::Skip("unrecognised yori entry");

#[derive(Deserialize)]
#[serde(tag = "format", rename_all = "lowercase")]
pub(super) enum Schema {
    Json(Json),
    Toml(Toml),
}

#[derive(Deserialize)]
pub(super) struct Json {
    servers: String,
    environment: String,
    token_reference: String,
}

#[derive(Deserialize)]
pub(super) struct Toml {
    servers: String,
    environment: String,
    pass_if_set: String,
}

pub(super) fn merge(schema: &Schema, text: &str, setup: &Setup<'_>) -> io::Result<Edit> {
    let binary = setup.binary.to_str().ok_or_else(damaged)?;
    match schema {
        Schema::Toml(keys) => toml_server(text, setup.action, binary, keys),
        Schema::Json(keys) => json_server(text, setup.action, binary, keys),
    }
}

fn damaged() -> io::Error {
    io::Error::other("damaged server configuration")
}

fn owned<'a>(command: &str, mut args: impl Iterator<Item = Option<&'a str>>) -> bool {
    let command = Path::new(command);
    if !command.file_name().is_some_and(|n| n == "yori" || n == "yori.exe") {
        return false;
    }
    args.next().flatten() == Some("mcp")
        && args.next().is_none_or(|a| a == Some("--orchestrate"))
        && args.next().is_none()
}

fn skip_unmanaged<T>(entry: Option<&T>, recognizes: fn(&T) -> bool, action: Action, text: &str) -> Option<Edit> {
    match entry {
        Some(entry) if !recognizes(entry) => Some(FOREIGN),
        None if action == Action::Remove => Some(Edit::Content(text.into())),
        _ => None,
    }
}

fn json_server(text: &str, action: Action, binary: &str, keys: &Json) -> io::Result<Edit> {
    if comments(text) {
        return Ok(Edit::Skip("contains comments"));
    }
    let mut doc = parse_json(text)?;
    let before = doc.clone();
    let servers = json_object(&mut doc, &keys.servers)?;
    if let Some(edit) = skip_unmanaged(servers.get("yori"), owns_json, action, text) {
        return Ok(edit);
    }
    match action {
        Action::Remove => {
            servers.shift_remove("yori");
        }
        Action::Install => {
            let entry = servers.entry("yori").or_insert_with(|| json!({"command":binary,"args":["mcp"]}));
            update_json(entry, binary, keys)?;
        }
    }
    if doc == before {
        return Ok(Edit::Content(text.into()));
    }
    Ok(Edit::Content(format_json(text, &doc)?))
}

fn parse_json(text: &str) -> io::Result<Value> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text).map_err(|_| damaged())
}

fn json_object<'a>(parent: &'a mut Value, name: &str) -> io::Result<&'a mut serde_json::Map<String, Value>> {
    let object = parent.as_object_mut().ok_or_else(damaged)?;
    object.entry(name).or_insert_with(|| json!({})).as_object_mut().ok_or_else(damaged)
}

fn owns_json(entry: &Value) -> bool {
    let command = entry["command"].as_str().unwrap_or_default();
    let args = entry["args"].as_array().into_iter().flatten().map(Value::as_str);
    owned(command, args) && entry.get("url").is_none()
}

fn update_json(entry: &mut Value, binary: &str, keys: &Json) -> io::Result<()> {
    if !entry["command"].as_str().is_some_and(|s| guard::stable(Path::new(s))) {
        entry["command"] = json!(binary);
    }
    let env = json_object(entry, &keys.environment)?;
    // Remove unsafe references written by previous setups, even if the command is unchanged.
    env.shift_remove("YORI_HOME");
    env.insert("YORI_TERMINAL_TOKEN".into(), Value::String(keys.token_reference.clone()));
    Ok(())
}

fn format_json(text: &str, doc: &Value) -> io::Result<String> {
    if !text.is_empty() && !text.trim_end().contains('\n') {
        return Ok(format!("{doc}{}", &text[text.trim_end().len()..]));
    }
    let indent = text
        .lines()
        .find(|s| s.starts_with([' ', '\t']) && !s.trim().is_empty())
        .map(|line| &line[..line.len() - line.trim_start().len()])
        .unwrap_or("  ");
    let mut bytes = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    doc.serialize(&mut serde_json::Serializer::with_formatter(&mut bytes, fmt))?;
    let mut out = String::from_utf8(bytes).map_err(io::Error::other)?;
    if text.is_empty() || text.ends_with('\n') {
        out.push('\n');
    }
    Ok(line_endings(text, out))
}

fn line_endings(original: &str, updated: String) -> String {
    if original.contains("\r\n") { updated.replace("\r\n", "\n").replace('\n', "\r\n") } else { updated }
}

fn comments(text: &str) -> bool {
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            '/' if !quoted && matches!(chars.peek(), Some('/' | '*')) => return true,
            _ => {}
        }
    }
    false
}

fn toml_server(text: &str, action: Action, binary: &str, keys: &Toml) -> io::Result<Edit> {
    let mut doc = text.parse::<DocumentMut>().map_err(|_| damaged())?;
    let original = doc.to_string();
    let mut parent = Table::new();
    parent.set_implicit(true);
    let item = doc.entry(&keys.servers).or_insert(Item::Table(parent));
    let inline = item.is_inline_table();
    let servers = item.as_table_like_mut().ok_or_else(damaged)?;
    if let Some(edit) = skip_unmanaged(servers.get("yori"), owns_toml, action, text) {
        return Ok(edit);
    }
    match action {
        Action::Remove => {
            servers.remove("yori");
        }
        Action::Install => {
            let empty = if inline { value(InlineTable::new()) } else { Item::Table(Table::new()) };
            let server = servers.entry("yori").or_insert(empty).as_table_like_mut().ok_or_else(damaged)?;
            update_toml(server, binary, keys)?;
        }
    }
    let updated = doc.to_string();
    Ok(Edit::Content(if updated == original { text.into() } else { line_endings(text, updated) }))
}

fn owns_toml(entry: &Item) -> bool {
    let Some(table) = entry.as_table_like() else { return false };
    let command = table.get("command").and_then(Item::as_str).unwrap_or_default();
    let args = table.get("args").and_then(Item::as_array).into_iter().flatten().map(toml_edit::Value::as_str);
    owned(command, args) && !table.contains_key("url")
}

fn update_toml(server: &mut dyn toml_edit::TableLike, binary: &str, keys: &Toml) -> io::Result<()> {
    if !server.get("command").and_then(Item::as_str).is_some_and(|s| guard::stable(Path::new(s))) {
        let mut command = toml_edit::Value::from(binary);
        if let Some(old) = server.get("command").and_then(Item::as_value) {
            *command.decor_mut() = old.decor().clone();
        }
        server.insert("command", Item::Value(command));
    }
    server.entry("args").or_insert(value(Array::from_iter(["mcp"])));
    if let Some(env) = server.get_mut(&keys.environment) {
        let env = env.as_table_like_mut().ok_or_else(damaged)?;
        for name in ENV {
            env.remove(name);
        }
    }
    let vars = server.entry(&keys.pass_if_set).or_insert(value(Array::new())).as_array_mut().ok_or_else(damaged)?;
    for name in ENV {
        if !vars.iter().any(|v| v.as_str() == Some(name)) {
            vars.push(name);
        }
    }
    Ok(())
}
