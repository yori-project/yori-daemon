//! Editing a JSON settings file somebody else owns: its other keys, their
//! order, its indentation and its line endings stay.

use crate::Reason;
use serde::Serialize as _;
use serde_json::{Map, Value, json};

/// `text` with `change` made to its top object.
pub(super) fn edit(text: &str, change: impl FnOnce(&mut Value) -> Result<(), Reason>) -> Result<String, Reason> {
    let mut doc = parse(text)?;
    let before = doc.clone();
    change(&mut doc)?;
    if doc == before { Ok(text.into()) } else { formatted_as(text, &doc) }
}

pub(super) fn parse(text: &str) -> Result<Value, Reason> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    if has_comments(text) {
        return Err(Reason::HasComments);
    }
    serde_json::from_str(text).map_err(|_| Reason::Unreadable)
}

/// The object at `name` in `parent`, made if it isn't there.
pub(super) fn object<'a>(parent: &'a mut Value, name: &str) -> Result<&'a mut Map<String, Value>, Reason> {
    let object = parent.as_object_mut().ok_or(Reason::Unreadable)?;
    object.entry(name).or_insert_with(|| json!({})).as_object_mut().ok_or(Reason::Unreadable)
}

fn formatted_as(text: &str, doc: &Value) -> Result<String, Reason> {
    if !text.is_empty() && !text.trim_end().contains('\n') {
        return Ok(format!("{doc}{}", &text[text.trim_end().len()..]));
    }
    let indent = text
        .lines()
        .find(|line| line.starts_with([' ', '\t']) && !line.trim().is_empty())
        .map_or("  ", |line| &line[..line.len() - line.trim_start().len()]);
    let mut bytes = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    doc.serialize(&mut serde_json::Serializer::with_formatter(&mut bytes, formatter))
        .map_err(|_| Reason::Unreadable)?;
    let mut out = String::from_utf8(bytes).map_err(|_| Reason::Unreadable)?;
    if text.is_empty() || text.ends_with('\n') {
        out.push('\n');
    }
    Ok(line_endings_of(text, out))
}

pub(super) fn line_endings_of(original: &str, updated: String) -> String {
    if original.contains("\r\n") { updated.replace("\r\n", "\n").replace('\n', "\r\n") } else { updated }
}

fn has_comments(text: &str) -> bool {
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
