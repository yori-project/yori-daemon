//! An example repository (`tests/example/`) generated and checked end to
//! end, as `yori-schema` does a real one: its checked-in generated code
//! is what its schemas make, compiles and round-trips, and a change to it
//! is caught until it is generated again or, past the baseline, refused.

use std::path::{Path, PathBuf};

use prost::Message;
use prost_reflect::DescriptorPool;
use yori_schema::{Breach, CONFIG_FILE, Config, Rule};

/// The example's generated code, compiled as a crate that owns a
/// protocol compiles its own.
#[allow(dead_code, reason = "the example's generated code has more than the tests use")]
mod generated {
    include!("example/generated/mod.rs");
}

#[allow(dead_code, reason = "the example's constants have more than the tests use")]
mod capability {
    include!("example/capability.rs");
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/example")
}

/// A copy of the example in a scratch folder, to change.
fn example_copy() -> tempfile::TempDir {
    let copy = tempfile::tempdir().unwrap();
    copy_folder(&example(), copy.path());
    copy
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_folder(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn config(folder: &Path) -> Config {
    Config::read(&folder.join(CONFIG_FILE)).unwrap()
}

fn rules(breaches: &[Breach]) -> Vec<(Rule, String)> {
    breaches.iter().map(|breach| (breach.rule, breach.at.clone())).collect()
}

fn edit(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{} lacks {from:?}", path.display());
    std::fs::write(path, text.replace(from, to)).unwrap();
}

#[test]
fn the_checked_in_generated_files_are_what_the_example_s_schemas_make() {
    let breaches = yori_schema::check(&config(&example())).unwrap();
    assert_eq!(breaches, [], "run `yori-schema generate` in tests/example");
}

#[test]
fn separate_rust_files_keep_the_package_and_wire_descriptors() {
    let copy = example_copy();
    let generated = copy.path().join("generated");
    let descriptors = std::fs::read(generated.join("descriptors.binpb")).unwrap();
    let settings = copy.path().join(CONFIG_FILE);
    edit(
        &settings,
        "generated = \"generated\"",
        "generated = \"generated\"\nseparate_files = [\"yori/notes/m1/notes.proto\"]",
    );
    let config = config(copy.path());
    yori_schema::generate(&config).unwrap();
    let parent = std::fs::read_to_string(generated.join("yori.notes.m1.rs")).unwrap();
    assert!(parent.contains("include!(\"yori.notes.m1.notes.rs\");"));
    assert!(!parent.contains("pub struct Note"));
    let notes = std::fs::read_to_string(generated.join("yori.notes.m1.notes.rs")).unwrap();
    assert!(notes.contains("pub struct Note"));
    assert!(notes.contains("yori.notes.m1.Note"));
    assert_eq!(std::fs::read(generated.join("descriptors.binpb")).unwrap(), descriptors);
    assert!(yori_schema::check(&config).unwrap().is_empty());
}

#[test]
fn selected_payloads_can_own_redacted_debug_without_patching_generated_rust() {
    let copy = example_copy();
    edit(
        &copy.path().join(CONFIG_FILE),
        "generated = \"generated\"",
        "generated = \"generated\"\nredacted_debug = [\".yori.files.m1.Page\"]",
    );
    yori_schema::generate(&config(copy.path())).unwrap();
    let generated = std::fs::read_to_string(copy.path().join("generated/yori.files.m1.rs")).unwrap();
    assert!(generated.contains("#[prost(skip_debug)]\npub struct Page"));
    assert!(yori_schema::check(&config(copy.path())).unwrap().is_empty());
}

#[test]
fn the_generated_code_round_trips_a_file_body() {
    use generated::yori::files::m1::{Notebook, Page};
    let notebook = Notebook { required: vec![], pages: vec![Page { id: 7, text: "first".into() }] };
    assert_eq!(Notebook::decode(notebook.encode_to_vec().as_slice()).unwrap(), notebook);
    assert_eq!(capability::NOTES_PROTOCOL, ["notes", "note-colours"]);
}

#[test]
fn the_generated_descriptors_keep_yori_s_options() {
    let pool = DescriptorPool::decode(include_bytes!("example/generated/descriptors.binpb").as_slice()).unwrap();
    let key = pool.get_extension_by_name("yori.key").expect("the options are in the descriptors");
    let page = pool.get_message_by_name("yori.files.m1.Page").unwrap();
    let marked: Vec<String> = page
        .fields()
        .filter(|field| field.options().get_extension(&key).as_bool() == Some(true))
        .map(|field| field.name().to_string())
        .collect();
    assert_eq!(marked, ["id"]);
}

#[test]
fn each_generated_message_names_its_descriptor() {
    use generated::yori::files::m1::{Notebook, Page};
    use prost::Name;
    let pool = DescriptorPool::decode(include_bytes!("example/generated/descriptors.binpb").as_slice()).unwrap();
    for name in [Notebook::full_name(), Page::full_name()] {
        assert!(pool.get_message_by_name(&name).is_some(), "{name} isn't in the descriptors");
    }
    assert_eq!(Page::full_name(), "yori.files.m1.Page");
}

#[test]
fn a_generated_file_edited_added_or_removed_by_hand_is_refused() {
    let copy = example_copy();
    let generated = copy.path().join("generated");
    edit(&generated.join("yori.notes.m1.rs"), "pub id: u64", "pub id: u32");
    std::fs::remove_file(generated.join("yori.files.m1.rs")).unwrap();
    std::fs::write(generated.join("left.rs"), "").unwrap();
    edit(&copy.path().join("capability.rs"), "\"notes\"", "\"note\"");
    let found = rules(&yori_schema::check(&config(copy.path())).unwrap());
    let at = |name: &str| generated.join(name).display().to_string();
    assert!(found.contains(&(Rule::GeneratedCode, at("yori.notes.m1.rs"))), "{found:?}");
    assert!(found.contains(&(Rule::GeneratedCode, at("yori.files.m1.rs"))), "{found:?}");
    assert!(found.contains(&(Rule::GeneratedCode, at("left.rs"))), "{found:?}");
    let constants = copy.path().join("capability.rs").display().to_string();
    assert!(found.contains(&(Rule::GeneratedCode, constants)), "{found:?}");
    yori_schema::generate(&config(copy.path())).unwrap();
    assert_eq!(yori_schema::check(&config(copy.path())).unwrap(), [], "generating again makes them current");
    assert!(!generated.join("left.rs").exists());
}

#[test]
fn a_schema_changed_is_refused_until_generated_and_an_addition_then_passes() {
    let copy = example_copy();
    edit(
        &copy.path().join("proto/yori/notes/m1/notes.proto"),
        "Colour colour = 3;",
        "Colour colour = 3;\n  bool pinned = 4;",
    );
    let found = rules(&yori_schema::check(&config(copy.path())).unwrap());
    assert!(found.iter().all(|(rule, _)| *rule == Rule::GeneratedCode) && !found.is_empty(), "{found:?}");
    yori_schema::generate(&config(copy.path())).unwrap();
    assert_eq!(yori_schema::check(&config(copy.path())).unwrap(), []);
}

#[test]
fn after_a_baseline_is_written_a_removal_from_it_is_refused() {
    let copy = example_copy();
    yori_schema::write_baseline(&config(copy.path())).unwrap();
    edit(&copy.path().join("proto/yori/notes/m1/notes.proto"), "  string text = 2;\n", "");
    edit(
        &copy.path().join("capabilities.toml"),
        "    { name = \"note-colours\", protocol = \"notes\", release = \"1.1.0\" },\n",
        "",
    );
    yori_schema::generate(&config(copy.path())).unwrap();
    let found = rules(&yori_schema::check(&config(copy.path())).unwrap());
    assert_eq!(
        found,
        [
            (Rule::FieldRemoved, "yori.notes.m1.Note.text".to_string()),
            (Rule::CapabilityRemoved, "note-colours".to_string())
        ]
    );
}

#[test]
fn a_baseline_is_refused_while_check_refuses_anything_and_nothing_is_written() {
    let copy = example_copy();
    let released = copy.path().join("released/descriptors.binpb");
    let before = std::fs::read(&released).unwrap();
    edit(&copy.path().join("generated/yori.notes.m1.rs"), "pub id: u64", "pub id: u32");
    let error = yori_schema::write_baseline(&config(copy.path())).unwrap_err();
    assert!(format!("{error:#}").contains("yori.notes.m1.rs"), "{error:#}");
    assert_eq!(std::fs::read(&released).unwrap(), before, "the baseline is untouched");
}

#[test]
fn a_generated_folder_that_is_or_holds_a_schema_folder_is_refused() {
    for generated in ["proto", "."] {
        let copy = example_copy();
        edit(&copy.path().join(CONFIG_FILE), "generated = \"generated\"", &format!("generated = \"{generated}\""));
        let error = Config::read(&copy.path().join(CONFIG_FILE)).unwrap_err();
        assert!(format!("{error:#}").contains("holds schema folder"), "{generated}: {error:#}");
    }
}

#[test]
fn a_generated_folder_holding_a_folder_is_refused() {
    let copy = example_copy();
    std::fs::create_dir(copy.path().join("generated/kept")).unwrap();
    let error = yori_schema::check(&config(copy.path())).unwrap_err();
    assert!(format!("{error:#}").contains("holds a folder"), "{error:#}");
    let error = yori_schema::generate(&config(copy.path())).unwrap_err();
    assert!(format!("{error:#}").contains("holds a folder"), "{error:#}");
    assert!(copy.path().join("generated/kept").is_dir(), "nothing removed");
}
