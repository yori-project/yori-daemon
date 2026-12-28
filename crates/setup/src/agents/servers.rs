//! Yori's MCP servers in an agent's settings. A name alone never proves that
//! an entry is Yori's: the program and its arguments do.

use super::json::{self, line_endings_of, object};
use super::{Action, Server};
use crate::Reason;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, value};

/// What a server needs of the terminal it runs in, which some agents don't
/// pass on by themselves.
const TERMINAL_VARS: [&str; 2] = ["YORI_TERMINAL_TOKEN", "YORI_HOME"];

/// How an agent's file lists servers.
#[derive(Debug, Deserialize)]
#[serde(tag = "format", rename_all = "lowercase")]
pub(super) enum Schema {
    Json(Json),
    Toml(Toml),
}

#[derive(Debug, Deserialize)]
pub(super) struct Json {
    pub(super) servers: String,
    pub(super) environment: String,
    /// How the token's variable is named in a value; `None` for an agent that
    /// passes its whole environment on.
    pub(super) token_reference: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Toml {
    pub(super) servers: String,
    pub(super) environment: String,
    pub(super) pass_if_set: String,
}

impl Schema {
    pub(super) fn merge(&self, text: &str, action: Action, server: &Server, yori: &str) -> Result<String, Reason> {
        match self {
            Schema::Json(keys) => json::edit(text, |doc| keys.merge(doc, action, server, yori)),
            Schema::Toml(keys) => keys.merge(text, action, server, yori),
        }
    }

    pub(super) fn is_there(&self, text: &str, server: &Server) -> Result<bool, Reason> {
        Ok(match self {
            Schema::Json(keys) => is_ours_json(server, &json::parse(text)?[&keys.servers][server.name]),
            Schema::Toml(keys) => {
                let doc = text.parse::<DocumentMut>().map_err(|_| Reason::Unreadable)?;
                let listed = doc.get(&keys.servers).and_then(Item::as_table_like);
                listed.and_then(|servers| servers.get(server.name)).is_some_and(|entry| is_ours_toml(server, entry))
            }
        })
    }
}

fn is_ours<'a>(server: &Server, command: &str, args: impl Iterator<Item = Option<&'a str>>) -> bool {
    let program = Path::new(command).file_name();
    if !program.is_some_and(|name| name == "yori" || name == "yori.exe") {
        return false;
    }
    let args: Option<Vec<&str>> = args.collect();
    let Some(extra) = args.as_deref().and_then(|args| args.strip_prefix(server.args)) else { return false };
    extra.is_empty() || server.optional_flag.is_some_and(|flag| extra == [flag])
}

fn is_ours_json(server: &Server, entry: &Value) -> bool {
    let command = entry["command"].as_str().unwrap_or_default();
    let args = entry["args"].as_array().into_iter().flatten().map(Value::as_str);
    entry.is_object() && entry.get("url").is_none() && is_ours(server, command, args)
}

fn is_ours_toml(server: &Server, entry: &Item) -> bool {
    let Some(table) = entry.as_table_like() else { return false };
    let command = table.get("command").and_then(Item::as_str).unwrap_or_default();
    let args = table.get("args").and_then(Item::as_array).into_iter().flatten().map(toml_edit::Value::as_str);
    !table.contains_key("url") && is_ours(server, command, args)
}

impl Json {
    fn merge(&self, doc: &mut Value, action: Action, server: &Server, yori: &str) -> Result<(), Reason> {
        let there = doc.get(&self.servers).and_then(|servers| servers.get(server.name));
        if there.is_some_and(|entry| !is_ours_json(server, entry)) {
            return Err(Reason::Foreign);
        }
        if action == Action::Remove && there.is_none() {
            return Ok(());
        }
        let servers = object(doc, &self.servers)?;
        if action == Action::Remove {
            servers.shift_remove(server.name);
            return Ok(());
        }
        let entry = servers.entry(server.name).or_insert_with(|| json!({ "command": yori, "args": server.args }));
        entry["command"] = json!(yori);
        self.set_environment(entry)
    }

    /// A home's path is never written: the server finds the default one, and
    /// one named here would follow the settings to another machine.
    fn set_environment(&self, entry: &mut Value) -> Result<(), Reason> {
        if self.token_reference.is_none() && entry.get(&self.environment).is_none() {
            return Ok(());
        }
        let environment = object(entry, &self.environment)?;
        for name in TERMINAL_VARS {
            environment.shift_remove(name);
        }
        if let Some(reference) = &self.token_reference {
            environment.insert(TERMINAL_VARS[0].into(), json!(reference));
        }
        if environment.is_empty() {
            entry.as_object_mut().ok_or(Reason::Unreadable)?.shift_remove(&self.environment);
        }
        Ok(())
    }
}

impl Toml {
    fn merge(&self, text: &str, action: Action, server: &Server, yori: &str) -> Result<String, Reason> {
        let mut doc = text.parse::<DocumentMut>().map_err(|_| Reason::Unreadable)?;
        let original = doc.to_string();
        let mut parent = Table::new();
        parent.set_implicit(true);
        let listed = doc.entry(&self.servers).or_insert(Item::Table(parent));
        let inline = listed.is_inline_table();
        let servers = listed.as_table_like_mut().ok_or(Reason::Unreadable)?;
        if servers.get(server.name).is_some_and(|entry| !is_ours_toml(server, entry)) {
            return Err(Reason::Foreign);
        }
        match action {
            Action::Remove => {
                servers.remove(server.name);
            }
            Action::Install => {
                let empty = if inline { value(InlineTable::new()) } else { Item::Table(Table::new()) };
                let entry = servers.entry(server.name).or_insert(empty);
                self.write_entry(entry.as_table_like_mut().ok_or(Reason::Unreadable)?, server, yori)?;
            }
        }
        let updated = doc.to_string();
        Ok(if updated == original { text.into() } else { line_endings_of(text, updated) })
    }

    fn write_entry(&self, entry: &mut dyn toml_edit::TableLike, server: &Server, yori: &str) -> Result<(), Reason> {
        let mut command = toml_edit::Value::from(yori);
        if let Some(old) = entry.get("command").and_then(Item::as_value) {
            // A comment beside it stays.
            *command.decor_mut() = old.decor().clone();
        }
        entry.insert("command", Item::Value(command));
        entry.entry("args").or_insert(value(Array::from_iter(server.args.iter().copied())));
        if let Some(environment) = entry.get_mut(&self.environment) {
            let environment = environment.as_table_like_mut().ok_or(Reason::Unreadable)?;
            for name in TERMINAL_VARS {
                environment.remove(name);
            }
        }
        let passed = entry.entry(&self.pass_if_set).or_insert(value(Array::new()));
        let passed = passed.as_array_mut().ok_or(Reason::Unreadable)?;
        for name in TERMINAL_VARS {
            if !passed.iter().any(|there| there.as_str() == Some(name)) {
                passed.push(name);
            }
        }
        Ok(())
    }
}
