//! A setting that has an agent show its chat's title. It is Yori's only while
//! it says exactly what Yori writes.

use super::{Action, json};
use crate::Reason;
use serde_json::Value;

pub(super) fn merge(key: &str, value: &Value, text: &str, action: Action) -> Result<String, Reason> {
    json::edit(text, |doc| {
        let top = doc.as_object_mut().ok_or(Reason::Unreadable)?;
        match (action, top.get(key)) {
            (Action::Install, None) => top.insert(key.into(), value.clone()),
            (Action::Remove, Some(now)) if now == value => top.shift_remove(key),
            (Action::Install, Some(now)) if now != value => return Err(Reason::Foreign),
            _ => None,
        };
        Ok(())
    })
}

pub(super) fn is_there(key: &str, value: &Value, text: &str) -> Result<bool, Reason> {
    Ok(json::parse(text)?.get(key) == Some(value))
}
