//! Reserved numbers and names, within a major: never used again, never
//! given up, for messages and enums alike.

use std::ops::Range;

use prost_reflect::{EnumDescriptor, EnumValueDescriptor, FieldDescriptor, MessageDescriptor};

use crate::breach::{Breach, Rule};

/// A field added since `old` that takes a number or a name `old` reserved.
pub(super) fn field_reuses_reserved(old: &MessageDescriptor, field: &FieldDescriptor) -> Option<Breach> {
    let number = old.reserved_ranges().any(|range| range.contains(&field.number()));
    let name = old.reserved_names().any(|name| name == field.name());
    reuse_breach(number, name, field.full_name())
}

/// An enum value added since `old` that takes a number or a name `old`
/// reserved.
pub(super) fn value_reuses_reserved(old: &EnumDescriptor, value: &EnumValueDescriptor) -> Option<Breach> {
    let number = old.reserved_ranges().any(|range| range.contains(&value.number()));
    let name = old.reserved_names().any(|name| name == value.name());
    reuse_breach(number, name, value.full_name())
}

fn reuse_breach(number: bool, name: bool, at: &str) -> Option<Breach> {
    if !number && !name {
        return None;
    }
    let found = format!("uses the reserved {}", if number { "number" } else { "name" });
    Some(Breach::new(Rule::ReservedReused, at, found))
}

/// Each number range and name `old` reserved that `new` no longer does.
pub(super) fn message_reserved_kept(old: &MessageDescriptor, new: &MessageDescriptor) -> Vec<Breach> {
    let widen = |range: Range<u32>| i64::from(range.start)..i64::from(range.end);
    let ranges = (old.reserved_ranges().map(widen).collect(), new.reserved_ranges().map(widen).collect());
    let names =
        (old.reserved_names().map(str::to_string).collect(), new.reserved_names().map(str::to_string).collect());
    given_up(old.full_name(), ranges, names)
}

/// Each number range and name `old` reserved that `new` no longer does.
pub(super) fn enum_reserved_kept(old: &EnumDescriptor, new: &EnumDescriptor) -> Vec<Breach> {
    let widen = |range: std::ops::RangeInclusive<i32>| i64::from(*range.start())..i64::from(*range.end()) + 1;
    let ranges = (old.reserved_ranges().map(widen).collect(), new.reserved_ranges().map(widen).collect());
    let names =
        (old.reserved_names().map(str::to_string).collect(), new.reserved_names().map(str::to_string).collect());
    given_up(old.full_name(), ranges, names)
}

type Was<T> = (Vec<T>, Vec<T>);

fn given_up(at: &str, (old_ranges, new_ranges): Was<Range<i64>>, (old_names, new_names): Was<String>) -> Vec<Breach> {
    let ranges = old_ranges.into_iter().filter(|range| !covered(range, &new_ranges)).map(|range| {
        Breach::new(Rule::ReservedRemoved, at, format!("reserved {} to {} no longer", range.start, range.end - 1))
    });
    let names = old_names
        .into_iter()
        .filter(|name| !new_names.contains(name))
        .map(|name| Breach::new(Rule::ReservedRemoved, at, format!("reserved \"{name}\" no longer")));
    ranges.chain(names).collect()
}

/// Whether every number of `range` is in one of `by`, however they split
/// it.
fn covered(range: &Range<i64>, by: &[Range<i64>]) -> bool {
    let mut sorted = by.to_vec();
    sorted.sort_by_key(|range| range.start);
    let mut reached = range.start;
    for part in sorted {
        if part.start <= reached && part.end > reached {
            reached = part.end;
        }
    }
    reached >= range.end
}
