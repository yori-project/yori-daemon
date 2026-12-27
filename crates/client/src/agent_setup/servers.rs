//! A name alone never proves that an existing server belongs to Yori.

use super::{Action, Setup, files::Edit};
use serde::Serialize;
use serde_json::{Value, json};
use std::{io, path::Path};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, value};

const ENV: [&str; 2] = ["YORI_TERMINAL_TOKEN", "YORI_HOME"];
const FOREIGN: Edit = Edit::Skip("unrecognised yori entry");

pub(super) fn merge(path: &Path, text: &str, setup: &Setup<'_>) -> io::Result<Edit> {
    let binary = setup.binary.to_str().ok_or_else(damaged)?;
    if path.extension().is_some_and(|ext| ext == "toml") {
        toml_server(text, setup.action, binary)
    } else {
        json_server(text, setup.action, binary)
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

fn json_server(text: &str, action: Action, binary: &str) -> io::Result<Edit> {
    if comments(text) {
        return Ok(Edit::Skip("contains comments"));
    }
    let mut doc: Value =
        if text.trim().is_empty() { json!({}) } else { serde_json::from_str(text).map_err(|_| damaged())? };
    let before = doc.clone();
    let root = doc.as_object_mut().ok_or_else(damaged)?;
    let servers = root.entry("mcpServers").or_insert_with(|| json!({})).as_object_mut().ok_or_else(damaged)?;
    if let Some(entry) = servers.get("yori") {
        let command = entry["command"].as_str().unwrap_or_default();
        let args = entry["args"].as_array().into_iter().flatten().map(|v| v.as_str());
        if !owned(command, args) || entry.get("url").is_some() {
            return Ok(FOREIGN);
        }
    } else if action == Action::Remove {
        return Ok(Edit::Content(text.into()));
    }
    match action {
        Action::Remove => {
            servers.shift_remove("yori");
        }
        Action::Install => {
            let entry = servers.entry("yori").or_insert_with(|| json!({"command":binary,"args":["mcp"]}));
            if !entry["command"].as_str().is_some_and(|s| Path::new(s).is_file()) {
                entry["command"] = json!(binary);
            }
            let env = entry.as_object_mut().ok_or_else(damaged)?.entry("env").or_insert_with(|| json!({}));
            let env = env.as_object_mut().ok_or_else(damaged)?;
            for name in ENV {
                env.insert(name.into(), Value::String(format!("${{{name}}}")));
            }
        }
    }
    if doc == before {
        return Ok(Edit::Content(text.into()));
    }
    Ok(Edit::Content(format_json(text, &doc)?))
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
    if text.contains("\r\n") {
        out = out.replace('\n', "\r\n");
    }
    Ok(out)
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

fn toml_server(text: &str, action: Action, binary: &str) -> io::Result<Edit> {
    let mut doc = text.parse::<DocumentMut>().map_err(|_| damaged())?;
    if action == Action::Remove && !doc.contains_key("mcp_servers") {
        return Ok(Edit::Content(text.into()));
    }
    let original = doc.to_string();
    let mut parent = Table::new();
    parent.set_implicit(true);
    let item = doc.entry("mcp_servers").or_insert(Item::Table(parent));
    let inline = item.is_inline_table();
    let servers = item.as_table_like_mut().ok_or_else(damaged)?;
    if let Some(entry) = servers.get("yori") {
        let Some(table) = entry.as_table_like() else { return Ok(FOREIGN) };
        let command = table.get("command").and_then(Item::as_str).unwrap_or_default();
        let args = table.get("args").and_then(Item::as_array).into_iter().flatten().map(|v| v.as_str());
        if !owned(command, args) || table.contains_key("url") {
            return Ok(FOREIGN);
        }
    } else if action == Action::Remove {
        return Ok(Edit::Content(text.into()));
    }
    if action == Action::Remove {
        servers.remove("yori");
    } else {
        let empty = if inline { value(InlineTable::new()) } else { Item::Table(Table::new()) };
        let server = servers.entry("yori").or_insert(empty).as_table_like_mut().ok_or_else(damaged)?;
        update_toml(server, binary)?;
    }
    let updated = doc.to_string();
    Ok(Edit::Content(if updated == original { text.into() } else { updated }))
}

fn update_toml(server: &mut dyn toml_edit::TableLike, binary: &str) -> io::Result<()> {
    if !server.get("command").and_then(Item::as_str).is_some_and(|s| Path::new(s).is_file()) {
        let mut command = toml_edit::Value::from(binary);
        if let Some(old) = server.get("command").and_then(Item::as_value) {
            *command.decor_mut() = old.decor().clone();
        }
        server.insert("command", Item::Value(command));
    }
    server.entry("args").or_insert(value(Array::from_iter(["mcp"])));
    if let Some(env) = server.get_mut("env") {
        let env = env.as_table_like_mut().ok_or_else(damaged)?;
        for name in ENV {
            env.remove(name);
        }
    }
    let vars = server.entry("env_vars").or_insert(value(Array::new())).as_array_mut().ok_or_else(damaged)?;
    for name in ENV {
        if !vars.iter().any(|v| v.as_str() == Some(name)) {
            vars.push(name);
        }
    }
    Ok(())
}
