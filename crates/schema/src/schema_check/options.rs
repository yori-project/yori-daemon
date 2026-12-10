//! Reading Yori's options (`yori/options.proto`) from a pool's
//! descriptors: the one place that knows their names.

use prost_reflect::{
    DescriptorPool, DynamicMessage, EnumValueDescriptor, ExtensionDescriptor, FieldDescriptor, MessageDescriptor,
};

/// Yori's options as one pool defines them; an option the pool lacks (no
/// schema imports `yori/options.proto`) is set nowhere.
pub(super) struct YoriOptions {
    file: Option<ExtensionDescriptor>,
    record: Option<ExtensionDescriptor>,
    key: Option<ExtensionDescriptor>,
    text: Option<ExtensionDescriptor>,
    requires: Option<ExtensionDescriptor>,
    value_requires: Option<ExtensionDescriptor>,
}

impl YoriOptions {
    pub fn of(pool: &DescriptorPool) -> YoriOptions {
        YoriOptions {
            file: pool.get_extension_by_name("yori.file"),
            record: pool.get_extension_by_name("yori.record"),
            key: pool.get_extension_by_name("yori.key"),
            text: pool.get_extension_by_name("yori.text"),
            requires: pool.get_extension_by_name("yori.requires"),
            value_requires: pool.get_extension_by_name("yori.value_requires"),
        }
    }

    /// The kind `(yori.file)` gives a message, if it is set at all (an
    /// empty kind included).
    pub fn file_kind(&self, message: &MessageDescriptor) -> Option<String> {
        text(&message.options(), self.file.as_ref())
    }

    /// The kind `(yori.record)` gives a message, if it is set at all (an
    /// empty kind included).
    pub fn record_kind(&self, message: &MessageDescriptor) -> Option<String> {
        text(&message.options(), self.record.as_ref())
    }

    /// Whether `(yori.key)` marks a field.
    pub fn is_key(&self, field: &FieldDescriptor) -> bool {
        let Some(key) = &self.key else { return false };
        field.options().get_extension(key).as_bool() == Some(true)
    }

    /// Whether `(yori.text)` marks a field.
    pub fn is_utf8_field(&self, field: &FieldDescriptor) -> bool {
        let Some(text) = &self.text else { return false };
        field.options().get_extension(text).as_bool() == Some(true)
    }

    /// The feature `(yori.requires)` gives a `oneof` case, if any.
    pub fn requires(&self, field: &FieldDescriptor) -> Option<String> {
        text(&field.options(), self.requires.as_ref())
    }

    /// The feature `(yori.value_requires)` gives an enum value, if any.
    pub fn value_requires(&self, value: &EnumValueDescriptor) -> Option<String> {
        text(&value.options(), self.value_requires.as_ref())
    }
}

/// A string option's value, if it is set.
fn text(options: &DynamicMessage, option: Option<&ExtensionDescriptor>) -> Option<String> {
    let option = option?;
    if !options.has_extension(option) {
        return None;
    }
    options.get_extension(option).as_str().map(str::to_string)
}

/// Whether an option's value names a feature: set, and not empty.
pub(super) fn names_feature(feature: Option<String>) -> bool {
    feature.is_some_and(|feature| !feature.is_empty())
}
