//! A test for each rule: a change that breaks it is refused, naming where,
//! and the change the rule allows instead passes.

use prost_reflect::DescriptorPool;

use super::{check_schemas, protocols_that_dropped_a_major};
use crate::breach::{Breach, Rule};
use crate::compile::{compile, pool_of};

/// The schemas of `files`, each a package's name and its body, compiled
/// as yori-schema compiles a folder.
fn pool(files: &[(&str, &str)]) -> DescriptorPool {
    let sources: Vec<(String, String)> = files
        .iter()
        .map(|(package, body)| {
            let source = format!("syntax = \"proto3\";\npackage {package};\nimport \"yori/options.proto\";\n{body}\n");
            (format!("{}.proto", package.replace('.', "/")), source)
        })
        .collect();
    pool_of_sources(&sources)
}

/// The schemas of `files`, each a path and its whole source.
fn pool_of_sources(files: &[(String, String)]) -> DescriptorPool {
    let folder = tempfile::tempdir().unwrap();
    for (name, source) in files {
        let path = folder.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }
    let compiled = compile(folder.path()).unwrap();
    pool_of(&[&compiled.descriptors]).unwrap()
}

fn breaches_between(released: &[(&str, &str)], current: &[(&str, &str)]) -> Vec<Breach> {
    check_schemas(&pool(released), &pool(current))
}

/// The breaches of one package changed from `released` to `current`.
fn breaches(package: &str, released: &str, current: &str) -> Vec<Breach> {
    breaches_between(&[(package, released)], &[(package, current)])
}

fn refused(breaches: &[Breach], rule: Rule, at: &str) -> bool {
    breaches.iter().any(|breach| breach.rule == rule && breach.at == at)
}

const CLIENT: &str = "yori.client.m1";
const FILES: &str = "yori.files.m1";

#[test]
fn a_removed_field_is_refused_and_a_deprecated_one_passes() {
    let released = "message Note { uint32 id = 1; string text = 2; }";
    let found = breaches(CLIENT, released, "message Note { uint32 id = 1; }");
    assert!(refused(&found, Rule::FieldRemoved, "yori.client.m1.Note.text"), "{found:?}");
    let found = breaches(CLIENT, released, "message Note { uint32 id = 1; string text = 2 [deprecated = true]; }");
    assert_eq!(found, [], "a deprecated field is kept");
}

#[test]
fn a_reserved_number_or_name_used_again_is_refused_and_a_new_number_passes() {
    let released = "message Note { reserved 2; reserved \"text\"; uint32 id = 1; }";
    let found = breaches(CLIENT, released, "message Note { uint32 id = 1; string body = 2; }");
    assert!(refused(&found, Rule::ReservedReused, "yori.client.m1.Note.body"), "{found:?}");
    let found = breaches(CLIENT, released, "message Note { uint32 id = 1; string text = 3; }");
    assert!(refused(&found, Rule::ReservedReused, "yori.client.m1.Note.text"), "{found:?}");
    let found =
        breaches(CLIENT, released, "message Note { reserved 2; reserved \"text\"; uint32 id = 1; string body = 3; }");
    assert_eq!(found, [], "a field added at a new number");
}

#[test]
fn a_field_renumbered_retyped_relabelled_or_moved_into_a_oneof_is_refused() {
    let released = "message Note { uint32 id = 1; Body body = 2; } message Body {} message Other {}";
    let changes = [
        "message Note { uint32 id = 3; Body body = 2; }",
        "message Note { uint64 id = 1; Body body = 2; }",
        "message Note { uint32 id = 1; Other body = 2; }",
        "message Note { repeated uint32 id = 1; Body body = 2; }",
        "message Note { optional uint32 id = 1; Body body = 2; }",
        "message Note { oneof which { uint32 id = 1; } Body body = 2; }",
    ];
    for change in changes {
        let current = format!("{change} message Body {{}} message Other {{}}");
        let found = breaches(CLIENT, released, &current);
        let at = if change.contains("Other body") { "yori.client.m1.Note.body" } else { "yori.client.m1.Note.id" };
        assert!(refused(&found, Rule::FieldChanged, at), "{change}: {found:?}");
    }
    let current = "message Note { uint32 id = 1; Body body = 2; string text = 3; } message Body {} message Other {}";
    assert_eq!(breaches(CLIENT, released, current), [], "a field added");
}

#[test]
fn a_removed_message_enum_or_oneof_is_refused() {
    let released = "message Note { oneof which { uint32 id = 1; string name = 2; } } message Gone {} \
                    enum Kind { KIND_UNSPECIFIED = 0; }";
    let found = breaches(CLIENT, released, "message Note { uint32 id = 1; string name = 2; }");
    assert!(refused(&found, Rule::MessageRemoved, "yori.client.m1.Gone"), "{found:?}");
    assert!(refused(&found, Rule::EnumRemoved, "yori.client.m1.Kind"), "{found:?}");
    assert!(refused(&found, Rule::OneofRemoved, "yori.client.m1.Note.which"), "{found:?}");
    let current = format!("{released} message Added {{}} enum More {{ MORE_UNSPECIFIED = 0; }}");
    assert_eq!(breaches(CLIENT, released, &current), [], "a message and an enum added");
}

#[test]
fn an_enum_value_removed_or_renumbered_is_refused_and_one_added_passes() {
    let released = "enum Kind { KIND_UNSPECIFIED = 0; KIND_SHELL = 1; KIND_AGENT = 2; }";
    let found = breaches(CLIENT, released, "enum Kind { KIND_UNSPECIFIED = 0; KIND_SHELL = 1; }");
    assert!(refused(&found, Rule::EnumValueRemoved, "yori.client.m1.KIND_AGENT"), "{found:?}");
    let found = breaches(CLIENT, released, "enum Kind { KIND_UNSPECIFIED = 0; KIND_SHELL = 1; KIND_AGENT = 3; }");
    assert!(refused(&found, Rule::EnumValueRenumbered, "yori.client.m1.KIND_AGENT"), "{found:?}");
    let current = "enum Kind { KIND_UNSPECIFIED = 0; KIND_SHELL = 1; KIND_AGENT = 2; KIND_EDITOR = 3; }";
    assert_eq!(breaches(CLIENT, released, current), [], "a value added outside file schemas");
}

#[test]
fn an_enum_whose_zero_is_not_unspecified_is_refused_even_in_a_new_package() {
    let found = breaches_between(&[], &[(CLIENT, "enum Kind { KIND_SHELL = 0; }")]);
    assert!(refused(&found, Rule::EnumZeroNotUnspecified, "yori.client.m1.Kind"), "{found:?}");
    assert_eq!(breaches_between(&[], &[(CLIENT, "enum Kind { KIND_UNSPECIFIED = 0; }")]), []);
}

#[test]
fn a_package_not_named_by_protocol_and_major_is_refused() {
    let found = breaches_between(&[], &[("yori.client", "message Note {}")]);
    assert!(refused(&found, Rule::PackageName, "yori/client.proto"), "{found:?}");
}

#[test]
fn a_major_removed_before_the_release_after_the_next_is_refused() {
    let m1 = ("yori.client.m1", "message Note { uint32 id = 1; }");
    let m2 = ("yori.client.m2", "message Note { string id = 1; }");
    let found = breaches_between(&[m1], &[m2]);
    assert!(refused(&found, Rule::MajorRemoved, "yori.client.m1"), "{found:?}");
    assert_eq!(breaches_between(&[m1], &[m1, m2]), [], "a new major is compared with nothing");
    assert_eq!(breaches_between(&[m1, m2], &[m2]), [], "the release after the new major drops the one before");
    let found = breaches_between(&[m1, m2], &[m1]);
    assert!(refused(&found, Rule::MajorRemoved, "yori.client.m2"), "the newest major stays: {found:?}");
}

#[test]
fn a_protocol_dropped_a_major_only_once_its_last_release_had_two_and_the_earlier_is_gone() {
    let m1 = ("yori.client.m1", "message Note {}");
    let m2 = ("yori.client.m2", "message Note {}");
    let holder = ("yori.holder.m1", "message Hello {}");
    let released = pool(&[m1, m2, holder]);
    let both_kept = protocols_that_dropped_a_major(&released, &pool(&[m1, m2, holder]));
    assert!(both_kept.is_empty(), "the earlier major is still held: {both_kept:?}");
    let dropped = protocols_that_dropped_a_major(&released, &pool(&[m2, holder]));
    assert_eq!(dropped.into_iter().collect::<Vec<_>>(), ["client"]);
    let one_major = protocols_that_dropped_a_major(&pool(&[m1, holder]), &pool(&[m1]));
    assert!(one_major.is_empty(), "a protocol with one major dropped none: {one_major:?}");
}

const FILE_TOP: &str = "message Saved { option (yori.file) = \"saved\"; repeated string required = 1; ";

#[test]
fn a_list_of_messages_in_a_file_schema_without_one_key_is_refused() {
    let unkeyed = format!("{FILE_TOP} repeated Item items = 2; }} message Item {{ uint64 id = 1; }}");
    let found = breaches_between(&[], &[(FILES, &unkeyed)]);
    assert!(refused(&found, Rule::ListWithoutKey, "yori.files.m1.Saved.items"), "{found:?}");
    let two = format!(
        "{FILE_TOP} repeated Item items = 2; }} \
         message Item {{ uint64 id = 1 [(yori.key) = true]; string name = 2 [(yori.key) = true]; }}"
    );
    let found = breaches_between(&[], &[(FILES, &two)]);
    assert!(refused(&found, Rule::ListWithoutKey, "yori.files.m1.Saved.items"), "{found:?}");
    let keyed = format!(
        "{FILE_TOP} repeated Item items = 2; map<string, Item> named = 3; repeated uint32 sizes = 4; }} \
         message Item {{ uint64 id = 1 [(yori.key) = true]; }}"
    );
    assert_eq!(breaches_between(&[], &[(FILES, &keyed)]), [], "a keyed list, a map and a list of numbers");
    let in_a_message = "message Saved { repeated Item items = 1; } message Item { uint64 id = 1; }";
    assert_eq!(breaches_between(&[], &[(CLIENT, in_a_message)]), [], "a message schema's lists need no key");
}

/// A file schema whose `Kind` oneof and `Mode` enum are held either at
/// the top or inside a keyed list's items, with `extra` added to each.
fn file_schema(inside_items: bool, case: &str, value: &str) -> String {
    let (top, item) =
        if inside_items { ("", "Kind kind = 2; Mode mode = 3;") } else { ("Kind kind = 3; Mode mode = 4;", "") };
    format!(
        "{FILE_TOP} repeated Item items = 2; {top} }} \
         message Item {{ uint64 id = 1 [(yori.key) = true]; {item} }} \
         message Kind {{ oneof kind {{ string shell = 1; string agent = 2; {case} }} }} \
         enum Mode {{ MODE_UNSPECIFIED = 0; MODE_PLAIN = 1; {value} }}"
    )
}

#[test]
fn a_oneof_case_or_enum_value_added_at_a_file_s_top_is_refused_unless_it_needs_a_feature() {
    let released = file_schema(false, "", "");
    let grown = file_schema(false, "string editor = 3;", "MODE_RICH = 2;");
    let found = breaches(FILES, &released, &grown);
    assert!(refused(&found, Rule::GrowthOutsideKeyedItems, "yori.files.m1.Kind.editor"), "{found:?}");
    assert!(refused(&found, Rule::GrowthOutsideKeyedItems, "yori.files.m1.MODE_RICH"), "{found:?}");
    let required = file_schema(
        false,
        "string editor = 3 [(yori.requires) = \"editors\"];",
        "MODE_RICH = 2 [(yori.value_requires) = \"rich\"];",
    );
    assert_eq!(breaches(FILES, &released, &required), [], "behind a required feature");
    let empty = file_schema(false, "string editor = 3 [(yori.requires) = \"\"];", "");
    assert!(refused(&breaches(FILES, &released, &empty), Rule::GrowthOutsideKeyedItems, "yori.files.m1.Kind.editor"));
}

#[test]
fn a_oneof_case_or_enum_value_added_inside_a_keyed_list_s_items_passes() {
    let released = file_schema(true, "", "");
    let grown = file_schema(true, "string editor = 3;", "MODE_RICH = 2;");
    assert_eq!(breaches(FILES, &released, &grown), []);
}

#[test]
fn a_oneof_case_added_outside_file_schemas_or_to_a_new_oneof_passes() {
    let released = "message Kind { oneof kind { string shell = 1; } }";
    let grown = "message Kind { oneof kind { string shell = 1; string agent = 2; } }";
    assert_eq!(breaches(CLIENT, released, grown), [], "a message schema's oneof grows freely");
    let released = format!("{FILE_TOP} Kind kind = 2; }} message Kind {{}}");
    let current = format!("{FILE_TOP} Kind kind = 2; }} message Kind {{ oneof more {{ string a = 1; }} }}");
    assert_eq!(breaches(FILES, &released, &current), [], "a oneof new to the message");
}

#[test]
fn a_oneof_case_added_inside_a_map_s_values_passes() {
    let schema = |case: &str| {
        format!(
            "{FILE_TOP} map<string, Kind> kinds = 2; }} message Kind {{ oneof kind {{ string shell = 1; {case} }} }}"
        )
    };
    assert_eq!(breaches(FILES, &schema(""), &schema("string agent = 2;")), []);
}

#[test]
fn a_file_s_top_message_without_required_first_out_of_place_or_of_a_taken_kind_is_refused() {
    let top = |fields: &str| format!("message Saved {{ option (yori.file) = \"saved\"; {fields} }}");
    for fields in
        ["string name = 1;", "repeated string needs = 1;", "repeated bytes required = 1;", "string required = 1;"]
    {
        let found = breaches_between(&[], &[(FILES, &top(fields))]);
        assert!(refused(&found, Rule::FileTopMessage, "yori.files.m1.Saved"), "{fields}: {found:?}");
    }
    let found = breaches_between(&[], &[(CLIENT, &top("repeated string required = 1;"))]);
    assert!(refused(&found, Rule::FileTopMessage, "yori.client.m1.Saved"), "outside a file schema: {found:?}");
    let twice = format!(
        "{} message Other {{ option (yori.file) = \"saved\"; repeated string required = 1; }}",
        top("repeated string required = 1;")
    );
    let found = breaches_between(&[], &[(FILES, &twice)]);
    assert!(found.iter().any(|breach| breach.rule == Rule::FileTopMessage), "a kind taken twice: {found:?}");
    let good = top("repeated string required = 1; string name = 2;");
    assert_eq!(breaches_between(&[], &[(FILES, &good)]), [], "required first");
}

#[test]
fn a_schema_that_is_not_proto3_is_refused() {
    let proto2 = (
        "yori/client/m1.proto".to_string(),
        "syntax = \"proto2\";\npackage yori.client.m1;\nmessage Note {}\n".to_string(),
    );
    let found = check_schemas(&pool(&[]), &pool_of_sources(&[proto2]));
    assert!(refused(&found, Rule::Syntax, "yori/client/m1.proto"), "{found:?}");
}

#[test]
fn two_majors_may_hold_the_same_kind_of_file() {
    let top = "message Saved { option (yori.file) = \"saved\"; repeated string required = 1; }";
    assert_eq!(breaches_between(&[], &[(FILES, top), ("yori.files.m2", top)]), []);
}

#[test]
fn a_file_schema_s_message_nothing_holds_and_no_kind_marks_or_an_empty_kind_is_refused() {
    let loose = format!("{FILE_TOP} }} message Loose {{ string text = 1; }}");
    let found = breaches_between(&[], &[(FILES, &loose)]);
    assert!(refused(&found, Rule::FileTopMessage, "yori.files.m1.Loose"), "{found:?}");
    let empty = "message Saved { option (yori.file) = \"\"; repeated string required = 1; }";
    let found = breaches_between(&[], &[(FILES, empty)]);
    assert!(refused(&found, Rule::FileTopMessage, "yori.files.m1.Saved"), "{found:?}");
    let held = format!("{FILE_TOP} Held held = 2; }} message Held {{ string text = 1; }}");
    assert_eq!(breaches_between(&[], &[(FILES, &held)]), [], "a message a top message holds");
}

/// A file schema with a top message of kind "saved" and a record, `Entry`,
/// marked with `option`.
fn with_record(option: &str) -> String {
    format!("{FILE_TOP} }} message Entry {{ {option} string text = 1; }}")
}

#[test]
fn a_record_of_its_package_s_kind_of_file_needs_nothing_to_hold_it() {
    let record = with_record("option (yori.record) = \"saved\";");
    assert_eq!(breaches_between(&[], &[(FILES, &record)]), []);
}

#[test]
fn a_record_naming_no_kind_or_a_kind_its_package_lacks_or_outside_a_file_schema_is_refused() {
    for kind in ["", "other"] {
        let record = with_record(&format!("option (yori.record) = \"{kind}\";"));
        let found = breaches_between(&[], &[(FILES, &record)]);
        assert!(refused(&found, Rule::FileRecord, "yori.files.m1.Entry"), "{kind:?}: {found:?}");
    }
    let elsewhere = with_record("option (yori.record) = \"saved\";").replace(FILE_TOP, "message Saved { ");
    let other_major = "message Saved { option (yori.file) = \"saved\"; repeated string required = 1; }";
    let found = breaches_between(&[], &[(FILES, other_major), ("yori.files.m2", &elsewhere)]);
    assert!(refused(&found, Rule::FileRecord, "yori.files.m2.Entry"), "another major's kind: {found:?}");
    let outside = "message Entry { option (yori.record) = \"saved\"; string text = 1; }";
    let found = breaches_between(&[], &[(CLIENT, outside)]);
    assert!(refused(&found, Rule::FileRecord, "yori.client.m1.Entry"), "{found:?}");
}

#[test]
fn a_record_s_oneof_may_gain_a_case_with_no_required_feature() {
    let record = |case: &str| {
        format!(
            "{FILE_TOP} }} message Entry {{ option (yori.record) = \"saved\"; Kind kind = 1; }} \
             message Kind {{ oneof kind {{ string shell = 1; {case} }} }}"
        )
    };
    assert_eq!(breaches(FILES, &record(""), &record("string agent = 2;")), []);
}

#[test]
fn a_message_marked_both_a_file_s_top_message_and_a_record_is_refused() {
    let both = "message Saved { option (yori.file) = \"saved\"; option (yori.record) = \"saved\"; \
                repeated string required = 1; }";
    let found = breaches_between(&[], &[(FILES, both)]);
    assert!(refused(&found, Rule::FileRecord, "yori.files.m1.Saved"), "{found:?}");
}

#[test]
fn a_record_s_kind_changed_within_a_major_is_refused() {
    let two_kinds = "message Other { option (yori.file) = \"other\"; repeated string required = 1; }";
    let released = format!("{two_kinds} {}", with_record("option (yori.record) = \"saved\";"));
    for option in ["option (yori.record) = \"other\";", ""] {
        let current = format!(
            "{two_kinds} {} message Holder {{ option (yori.file) = \"held\"; repeated string required = 1; Entry entry = 2; }}",
            with_record(option)
        );
        let found = breaches(FILES, &released, &current);
        assert!(refused(&found, Rule::OptionChanged, "yori.files.m1.Entry"), "{option:?}: {found:?}");
    }
}

#[test]
fn a_oneof_with_a_field_beside_it_in_a_file_schema_is_refused() {
    let beside = |field: &str| {
        format!("{FILE_TOP} Kind kind = 2; }} message Kind {{ {field} oneof kind {{ string shell = 1; }} }}")
    };
    for field in ["string name = 2;", "optional string name = 2;", "oneof other { string name = 2; }"] {
        let found = breaches_between(&[], &[(FILES, &beside(field))]);
        assert!(refused(&found, Rule::OneofNotAlone, "yori.files.m1.Kind"), "{field}: {found:?}");
    }
    assert_eq!(breaches_between(&[], &[(FILES, &beside(""))]), [], "a oneof alone");
    let in_a_message = "message Kind { string name = 2; oneof kind { string shell = 1; } }";
    assert_eq!(breaches_between(&[], &[(CLIENT, in_a_message)]), [], "a message schema's oneof may share");
}

#[test]
fn a_reserved_range_or_name_given_up_or_narrowed_is_refused_and_one_split_passes() {
    let released = "message Note { reserved 2 to 4; reserved \"old\"; uint32 id = 1; }";
    let found = breaches(CLIENT, released, "message Note { reserved 2, 4; reserved \"old\"; uint32 id = 1; }");
    assert!(refused(&found, Rule::ReservedRemoved, "yori.client.m1.Note"), "narrowed: {found:?}");
    let found = breaches(CLIENT, released, "message Note { reserved 2 to 4; uint32 id = 1; }");
    assert!(refused(&found, Rule::ReservedRemoved, "yori.client.m1.Note"), "a name given up: {found:?}");
    let split = "message Note { reserved 2 to 3; reserved 4 to 6; reserved \"old\"; uint32 id = 1; }";
    assert_eq!(breaches(CLIENT, released, split), [], "the same numbers in two ranges, and more");
}

#[test]
fn an_enum_s_reserved_entries_are_kept_and_never_used_by_a_new_value() {
    let released = "enum Kind { KIND_UNSPECIFIED = 0; reserved 5 to 7; reserved \"KIND_OLD\"; }";
    let found = breaches(CLIENT, released, "enum Kind { KIND_UNSPECIFIED = 0; KIND_NEW = 6; KIND_OLD = 9; }");
    assert!(refused(&found, Rule::ReservedRemoved, "yori.client.m1.Kind"), "{found:?}");
    assert!(refused(&found, Rule::ReservedReused, "yori.client.m1.KIND_NEW"), "a reserved number: {found:?}");
    assert!(refused(&found, Rule::ReservedReused, "yori.client.m1.KIND_OLD"), "a reserved name: {found:?}");
    let kept = "enum Kind { KIND_UNSPECIFIED = 0; reserved 5 to 7; reserved \"KIND_OLD\"; KIND_NEW = 8; }";
    assert_eq!(breaches(CLIENT, released, kept), []);
}

/// A file schema with a keyed list of `Item`s, and `item` and `kind` as the
/// body of `Item` and of the `Kind` enum.
fn keyed_file(item: &str, kind: &str) -> String {
    format!(
        "{FILE_TOP} repeated Item items = 2; }} message Item {{ {item} }} enum Kind {{ KIND_UNSPECIFIED = 0; {kind} }}"
    )
}

#[test]
fn a_released_list_s_key_moved_is_refused_and_a_message_without_one_may_gain_it() {
    let released = keyed_file("uint64 id = 1 [(yori.key) = true]; string name = 2;", "");
    let moved = keyed_file("uint64 id = 1; string name = 2 [(yori.key) = true];", "");
    let found = breaches(FILES, &released, &moved);
    assert!(refused(&found, Rule::OptionChanged, "yori.files.m1.Item.id"), "{found:?}");
    let single = format!("{FILE_TOP} Note note = 2; }} message Note {{ uint64 id = 1; }}");
    let listed = format!(
        "{FILE_TOP} Note note = 2; repeated Note notes = 3; }} message Note {{ uint64 id = 1 [(yori.key) = true]; }}"
    );
    assert_eq!(breaches(FILES, &single, &listed), [], "a message never a list's items gains its key");
}

#[test]
fn a_required_feature_added_removed_or_changed_on_a_released_case_or_value_is_refused() {
    let case = |option: &str| {
        let item = "uint64 id = 1 [(yori.key) = true]; What what = 2;";
        format!("{} message What {{ oneof what {{ string a = 1 {option}; }} }}", keyed_file(item, ""))
    };
    let value = |option: &str| keyed_file("uint64 id = 1 [(yori.key) = true];", &format!("KIND_A = 1 {option};"));
    let pairs = [
        (case(""), case("[(yori.requires) = \"a\"]"), "yori.files.m1.What.a"),
        (case("[(yori.requires) = \"a\"]"), case(""), "yori.files.m1.What.a"),
        (case("[(yori.requires) = \"a\"]"), case("[(yori.requires) = \"b\"]"), "yori.files.m1.What.a"),
        (value(""), value("[(yori.value_requires) = \"a\"]"), "yori.files.m1.KIND_A"),
        (value("[(yori.value_requires) = \"a\"]"), value(""), "yori.files.m1.KIND_A"),
    ];
    for (released, current, at) in pairs {
        let found = breaches(FILES, &released, &current);
        assert!(refused(&found, Rule::OptionChanged, at), "{current}: {found:?}");
    }
    assert_eq!(breaches(FILES, &case("[(yori.requires) = \"a\"]"), &case("[(yori.requires) = \"a\"]")), []);
}

#[test]
fn a_file_s_kind_renamed_or_unmarked_within_a_major_is_refused() {
    let top = |option: &str| format!("message Saved {{ {option} repeated string required = 1; }}");
    let released = top("option (yori.file) = \"saved\";");
    for current in [top("option (yori.file) = \"kept\";"), top("")] {
        let found = breaches(FILES, &released, &current);
        assert!(refused(&found, Rule::OptionChanged, "yori.files.m1.Saved"), "{current}: {found:?}");
    }
}

#[test]
fn a_key_on_a_list_its_items_or_a_message_or_in_a_oneof_or_off_a_list_s_items_is_refused() {
    let misplaced = [
        "repeated uint64 ids = 1 [(yori.key) = true];",
        "Inner inner = 1 [(yori.key) = true];",
        "oneof which { uint64 id = 1 [(yori.key) = true]; }",
        "optional uint64 id = 1 [(yori.key) = true];",
        "double id = 1 [(yori.key) = true];",
    ];
    for item in misplaced {
        let source = format!("{} message Inner {{}}", keyed_file(item, ""));
        let found = breaches_between(&[], &[(FILES, &source)]);
        assert!(found.iter().any(|breach| breach.rule == Rule::KeyMisplaced), "{item}: {found:?}");
    }
    let single = format!("{FILE_TOP} Note note = 2; }} message Note {{ uint64 id = 1 [(yori.key) = true]; }}");
    let found = breaches_between(&[], &[(FILES, &single)]);
    assert!(refused(&found, Rule::KeyMisplaced, "yori.files.m1.Note.id"), "not a list's items: {found:?}");
    for key in ["uint64 id = 1", "string id = 1", "bytes id = 1", "sint32 id = 1"] {
        let item = format!("{key} [(yori.key) = true];");
        assert_eq!(breaches_between(&[], &[(FILES, &keyed_file(&item, ""))]), [], "{key}");
    }
}

#[test]
fn text_off_a_bytes_field_outside_a_keyed_item_or_outside_file_schemas_is_refused() {
    let (on_bytes, inside, files) = (
        "(yori.text) is on a bytes field",
        "(yori.text) is inside a keyed list's items, a map's values or a record",
        "(yori.text) is for file schemas",
    );
    let key = "uint64 id = 1 [(yori.key) = true];";
    let held_twice = format!(
        "{FILE_TOP} repeated Item items = 2; Place place = 3; }} message Item {{ {key} Place place = 2; }} \
         message Place {{ bytes path = 1 [(yori.text) = true]; }}"
    );
    let misplaced = [
        (FILES, keyed_file(&format!("{key} string path = 2 [(yori.text) = true];"), ""), "Item.path", on_bytes),
        (
            FILES,
            keyed_file(&format!("{key} map<string, bytes> paths = 2 [(yori.text) = true];"), ""),
            "Item.paths",
            on_bytes,
        ),
        (FILES, format!("{FILE_TOP} bytes path = 2 [(yori.text) = true]; }}"), "Saved.path", inside),
        (FILES, held_twice, "Place.path", inside),
        (CLIENT, "message Open { bytes path = 1 [(yori.text) = true]; }".to_string(), "Open.path", files),
    ];
    for (package, source, field, found) in misplaced {
        let breaches = breaches_between(&[], &[(package, &source)]);
        let at = format!("{package}.{field}");
        let refusal = Breach { rule: Rule::TextMisplaced, at: at.clone(), found: found.to_string() };
        assert!(breaches.contains(&refusal), "{at}: {breaches:?}");
    }
    let inner = format!("{key} Place place = 2; repeated bytes args = 3 [(yori.text) = true];");
    let placed =
        format!("{} message Place {{ optional bytes path = 1 [(yori.text) = true]; }}", keyed_file(&inner, ""));
    assert_eq!(breaches_between(&[], &[(FILES, &placed)]), [], "in an item, and in a message only an item holds");
}

#[test]
fn text_added_to_a_released_field_is_refused_and_taken_off_passes() {
    let item = |option: &str| keyed_file(&format!("uint64 id = 1 [(yori.key) = true]; bytes path = 2 {option};"), "");
    let (plain, text) = (item(""), item("[(yori.text) = true]"));
    let found = breaches(FILES, &plain, &text);
    assert!(refused(&found, Rule::OptionChanged, "yori.files.m1.Item.path"), "{found:?}");
    assert_eq!(breaches(FILES, &text, &plain), []);
    assert_eq!(breaches_between(&[], &[(FILES, &text)]), [], "a new field may have it");
}
