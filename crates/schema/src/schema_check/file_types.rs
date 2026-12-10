//! The types a file body can hold, and which of them sit inside a keyed
//! list's items: the part of a file an older release keeps whole, as its
//! bytes, when it can't understand an item.

use std::collections::{BTreeMap, HashMap, HashSet};

use prost_reflect::{DescriptorPool, EnumDescriptor, FieldDescriptor, Kind, MessageDescriptor};

use super::options::YoriOptions;
use super::package::Package;
use super::schemas;

/// Every message and enum reachable from the file schemas, and each
/// field of those messages that holds a message or an enum, by the type
/// it holds.
pub(super) struct FileTypes {
    messages: BTreeMap<String, MessageDescriptor>,
    enums: BTreeMap<String, EnumDescriptor>,
    uses: HashMap<String, Vec<FieldDescriptor>>,
    /// The records: each kept whole by a release that can't understand it,
    /// like a keyed list's item.
    records: HashSet<String>,
    options: YoriOptions,
}

impl FileTypes {
    /// The messages declared in a `yori.files.*` package, and every type
    /// their fields reach, wherever it is declared.
    pub fn of(pool: &DescriptorPool) -> FileTypes {
        let file_packages: HashSet<String> = schemas(pool)
            .map(|file| file.package_name().to_string())
            .filter(|name| Package::parse(name).is_some_and(|package| package.holds_files()))
            .collect();
        let mut types = FileTypes {
            messages: BTreeMap::new(),
            enums: BTreeMap::new(),
            uses: HashMap::new(),
            records: HashSet::new(),
            options: YoriOptions::of(pool),
        };
        for enumeration in pool.all_enums().filter(|enumeration| file_packages.contains(enumeration.package_name())) {
            types.enums.insert(enumeration.full_name().to_string(), enumeration);
        }
        let mut waiting: Vec<MessageDescriptor> =
            pool.all_messages().filter(|message| file_packages.contains(message.package_name())).collect();
        while let Some(message) = waiting.pop() {
            if types.messages.contains_key(message.full_name()) {
                continue;
            }
            waiting.extend(types.note_uses(&message));
            if types.options.record_kind(&message).is_some() {
                types.records.insert(message.full_name().to_string());
            }
            types.messages.insert(message.full_name().to_string(), message);
        }
        types
    }

    /// Notes each field of `message` by the type it holds, and returns the
    /// messages its fields hold.
    fn note_uses(&mut self, message: &MessageDescriptor) -> Vec<MessageDescriptor> {
        let mut held = Vec::new();
        for field in message.fields() {
            let name = match field.kind() {
                Kind::Message(inner) => {
                    held.push(inner.clone());
                    inner.full_name().to_string()
                }
                Kind::Enum(enumeration) => {
                    self.enums.insert(enumeration.full_name().to_string(), enumeration.clone());
                    enumeration.full_name().to_string()
                }
                _ => continue,
            };
            self.uses.entry(name).or_default().push(field);
        }
        held
    }

    /// The messages a file body can hold.
    pub fn messages(&self) -> impl Iterator<Item = &MessageDescriptor> {
        self.messages.values()
    }

    /// The enums a file body can hold.
    pub fn enums(&self) -> impl Iterator<Item = &EnumDescriptor> {
        self.enums.values()
    }

    /// Yori's options, as the pool defines them.
    pub fn options(&self) -> &YoriOptions {
        &self.options
    }

    /// How many of a message's fields are marked as its key.
    pub fn key_fields(&self, message: &MessageDescriptor) -> usize {
        message.fields().filter(|field| self.options.is_key(field)).count()
    }

    /// Whether a field of a message a file body can hold holds this
    /// message.
    pub fn is_held(&self, message: &str) -> bool {
        self.uses.contains_key(message)
    }

    /// Whether every place a message is held is inside a keyed list's
    /// items: it is the items (or a map's entries), a record, or held only
    /// by messages that are inside.
    /// Any other message held nowhere is a file's top message, so not
    /// inside.
    pub fn inside_keyed_items(&self, message: &str) -> bool {
        self.inside(message, &mut HashSet::new())
    }

    /// Whether every message holding a field of this enum is inside a
    /// keyed list's items. An enum held nowhere is not.
    pub fn enum_inside_keyed_items(&self, enumeration: &str) -> bool {
        let Some(uses) = self.uses.get(enumeration) else { return false };
        uses.iter().all(|field| self.inside_keyed_items(field.parent_message().full_name()))
    }

    /// `visiting` holds the path taken, to break cycles: a message reached
    /// again on it counts as not inside, which only makes the answer
    /// stricter.
    fn inside(&self, message: &str, visiting: &mut HashSet<String>) -> bool {
        if self.records.contains(message) {
            return true;
        }
        let Some(uses) = self.uses.get(message) else { return false };
        if !visiting.insert(message.to_string()) {
            return false;
        }
        let inside =
            uses.iter().all(|field| self.is_keyed(field) || self.inside(field.parent_message().full_name(), visiting));
        visiting.remove(message);
        inside
    }

    /// A map, matched by its key, or a list of messages whose items have
    /// exactly one key.
    fn is_keyed(&self, field: &FieldDescriptor) -> bool {
        match field.kind() {
            _ if field.is_map() => true,
            Kind::Message(items) if field.is_list() => self.key_fields(&items) == 1,
            _ => false,
        }
    }
}
