//! Yori's options compared with the last release's, within a major: a
//! file's or a record's kind, a list item's key and a required feature never change,
//! since releases of the major match items and leave files alone by them;
//! and `(yori.text)` is never added to a released field, since a release
//! reads every value an earlier one of its major wrote. Taking it off is
//! safe only for a release that also holds the field as bytes: the
//! keeping helpers no longer keep a value that isn't UTF-8 whole, and
//! their UTF-8 reading of that field panics at once.

use prost_reflect::{EnumDescriptor, MessageDescriptor};

use super::options::YoriOptions;
use crate::breach::{Breach, Rule};

/// The two pools' options, the last release's and now.
pub(super) struct BothOptions {
    pub released: YoriOptions,
    pub current: YoriOptions,
}

/// A message's `(yori.file)` or `(yori.record)` changed, its key moved or given up (a
/// message with none may gain one), a field's `(yori.requires)`
/// added, removed or changed, or its `(yori.text)` added (taken off, a
/// release that holds the field as bytes reads what earlier ones kept
/// whole).
pub(super) fn message_options_changed(
    options: &BothOptions,
    old: &MessageDescriptor,
    new: &MessageDescriptor,
) -> Vec<Breach> {
    let mut breaches = Vec::new();
    let (was, now) = (options.released.file_kind(old), options.current.file_kind(new));
    if was != now {
        breaches.push(changed(old.full_name(), "(yori.file)", &was, &now));
    }
    let (was, now) = (options.released.record_kind(old), options.current.record_kind(new));
    if was != now {
        breaches.push(changed(old.full_name(), "(yori.record)", &was, &now));
    }
    let had_key = old.fields().any(|field| options.released.is_key(&field));
    for old_field in old.fields() {
        let Some(new_field) = new.get_field_by_name(old_field.name()) else { continue };
        if had_key && options.released.is_key(&old_field) != options.current.is_key(&new_field) {
            let found = "(yori.key) moved: a released list's items keep their key within a major";
            breaches.push(Breach::new(Rule::OptionChanged, old_field.full_name(), found));
        }
        if !options.released.is_utf8_field(&old_field) && options.current.is_utf8_field(&new_field) {
            let found = "(yori.text) added: a release reads every value an earlier one of its major wrote";
            breaches.push(Breach::new(Rule::OptionChanged, old_field.full_name(), found));
        }
        let (was, now) = (options.released.requires(&old_field), options.current.requires(&new_field));
        if was != now {
            breaches.push(changed(old_field.full_name(), "(yori.requires)", &was, &now));
        }
    }
    breaches
}

/// An enum value's `(yori.value_requires)` added, removed or changed.
pub(super) fn enum_options_changed(options: &BothOptions, old: &EnumDescriptor, new: &EnumDescriptor) -> Vec<Breach> {
    let mut breaches = Vec::new();
    for value in old.values() {
        let Some(now_value) = new.get_value_by_name(value.name()) else { continue };
        let (was, now) = (options.released.value_requires(&value), options.current.value_requires(&now_value));
        if was != now {
            breaches.push(changed(value.full_name(), "(yori.value_requires)", &was, &now));
        }
    }
    breaches
}

fn changed(at: &str, option: &str, was: &Option<String>, now: &Option<String>) -> Breach {
    let say = |value: &Option<String>| value.as_ref().map_or("unset".to_string(), |value| format!("\"{value}\""));
    Breach::new(Rule::OptionChanged, at, format!("{option} {} → {} within a major", say(was), say(now)))
}
