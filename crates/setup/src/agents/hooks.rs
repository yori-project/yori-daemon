//! The command an agent runs as a chat starts, so Yori can reopen that very
//! chat: `yori remember-chat`.

use super::{Action, json};
use crate::Reason;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

const EVENT: &str = "SessionStart";
const ARGUMENT: &str = "remember-chat";
/// The entry's name, for an agent that names its hooks.
const NAME: &str = "yori-resume";

/// How an agent's file lists hooks.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Shape {
    /// `hooks.SessionStart` is a list of groups, each with a list of hooks.
    Grouped,
    /// Each name at the top has its events, and each event its hooks.
    Named,
}

pub(super) fn merge(shape: Shape, text: &str, action: Action, yori: &str) -> Result<String, Reason> {
    let command = command(yori);
    json::edit(text, |doc| match shape {
        Shape::Grouped => grouped(doc, action, &command),
        Shape::Named => named(doc, action, &command),
    })
}

pub(super) fn is_there(shape: Shape, text: &str) -> Result<bool, Reason> {
    let doc = json::parse(text)?;
    Ok(match shape {
        Shape::Grouped => groups(&doc["hooks"][EVENT]).any(is_ours),
        Shape::Named => hooks(&doc[NAME][EVENT]).any(is_ours),
    })
}

fn grouped(doc: &mut Value, action: Action, command: &str) -> Result<(), Reason> {
    let there = groups(&doc["hooks"][EVENT]).any(is_ours);
    match action {
        Action::Install if there => {
            let groups = listed_in(doc, "hooks")?.iter_mut();
            groups.filter_map(hooks_of).for_each(|hooks| point_at(hooks, command));
        }
        Action::Install => listed_in(doc, "hooks")?.push(json!({ "hooks": [entry(command)] })),
        Action::Remove if there => {
            // A group goes only if it held nothing but ours.
            let emptied = |group: &mut Value| hooks_of(group).is_some_and(|hooks| take_out(hooks) && hooks.is_empty());
            listed_in(doc, "hooks")?.retain_mut(|group| !emptied(group));
            prune(doc, "hooks");
        }
        Action::Remove => {}
    }
    Ok(())
}

fn named(doc: &mut Value, action: Action, command: &str) -> Result<(), Reason> {
    let there = is_in_named(doc)?;
    match action {
        Action::Install if there => point_at(listed_in(doc, NAME)?, command),
        Action::Install => listed_in(doc, NAME)?.push(entry(command)),
        Action::Remove if there => {
            take_out(listed_in(doc, NAME)?);
            prune(doc, NAME);
        }
        Action::Remove => {}
    }
    Ok(())
}

/// What the object at `name` lists for the event, both made if they aren't
/// there.
fn listed_in<'a>(doc: &'a mut Value, name: &str) -> Result<&'a mut Vec<Value>, Reason> {
    let events = json::object(doc, name)?;
    events.entry(EVENT).or_insert_with(|| json!([])).as_array_mut().ok_or(Reason::Unreadable)
}

/// Once ours is out, leave no empty list or object where it was.
fn prune(doc: &mut Value, name: &str) {
    let Some(events) = doc[name].as_object_mut() else { return };
    if events.get(EVENT) == Some(&json!([])) {
        events.shift_remove(EVENT);
    }
    if events.is_empty()
        && let Some(top) = doc.as_object_mut()
    {
        top.shift_remove(name);
    }
}

/// Whether ours is in the entry of its name. One that lists only other hooks
/// for the event is somebody else's; one that lists none has room for ours.
fn is_in_named(doc: &Value) -> Result<bool, Reason> {
    let Some(entry) = doc.get(NAME) else { return Ok(false) };
    let nothing = json!([]);
    let listed = entry.as_object().map(|events| events.get(EVENT).unwrap_or(&nothing));
    match listed.and_then(Value::as_array) {
        Some(listed) if listed.iter().any(is_ours) => Ok(true),
        Some(listed) if listed.is_empty() => Ok(false),
        _ => Err(Reason::Foreign),
    }
}

fn entry(command: &str) -> Value {
    json!({ "type": "command", "command": command })
}

/// The hooks of a group; none for one of a shape Yori doesn't know, which is
/// left as it is.
fn hooks_of(group: &mut Value) -> Option<&mut Vec<Value>> {
    group.get_mut("hooks")?.as_array_mut()
}

/// Only the command is Yori's: what the person added beside it, such as a
/// timeout, stays.
fn point_at(hooks: &mut [Value], command: &str) {
    for hook in hooks.iter_mut().filter(|hook| is_ours(hook)) {
        hook["command"] = json!(command);
    }
}

/// Whether any of `hooks` was Yori's.
fn take_out(hooks: &mut Vec<Value>) -> bool {
    let before = hooks.len();
    hooks.retain(|hook| !is_ours(hook));
    hooks.len() < before
}

fn groups(event: &Value) -> impl Iterator<Item = &Value> {
    event.as_array().into_iter().flatten().flat_map(|group| hooks(&group["hooks"]))
}

fn hooks(listed: &Value) -> impl Iterator<Item = &Value> {
    listed.as_array().into_iter().flatten()
}

/// Whether a hook runs `yori remember-chat` and nothing else, wherever that
/// `yori` is.
fn is_ours(hook: &Value) -> bool {
    let command = hook["command"].as_str().unwrap_or_default();
    let Some(raw) = command.strip_suffix(ARGUMENT).and_then(|rest| rest.strip_suffix(' ')) else { return false };
    let Some(program) = single_program_token(raw) else { return false };
    Path::new(&program).file_name().is_some_and(|name| name == "yori")
}

fn single_program_token(raw: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/_.-+,@=".contains(c);
    if !raw.is_empty() && raw.chars().all(plain) {
        return Some(raw.to_string());
    }
    let inner = raw.strip_prefix('\'')?.strip_suffix('\'')?;
    let unescaped = inner.replace(r"'\''", "\0");
    if unescaped.contains('\'') {
        return None;
    }
    Some(unescaped.replace('\0', "'"))
}

/// Run by a shell, so a home with a space in it needs quoting.
fn command(yori: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/_.-+,@=".contains(c);
    if yori.chars().all(plain) {
        return format!("{yori} {ARGUMENT}");
    }
    format!("'{}' {ARGUMENT}", yori.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests;
