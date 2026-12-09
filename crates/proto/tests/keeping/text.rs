//! Text files: keys a struct doesn't know and enum values this release
//! can't read kept and written back, and the features a file requires
//! checked before the rest of it is read.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use yori_proto::keeping::{NeedsFeatures, NotRead, OrUnknown, OtherKeys, read_json};

/// A layout, as this release knows it.
#[derive(Debug, Serialize, Deserialize)]
struct Layout {
    #[serde(default)]
    required: Vec<String>,
    version: u32,
    panes: Vec<Pane>,
    #[serde(flatten)]
    other: OtherKeys,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pane {
    name: String,
    kind: OrUnknown<PaneKind>,
    #[serde(flatten)]
    other: OtherKeys,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PaneKind {
    Terminal,
    Viewer {
        path: String,
        #[serde(flatten)]
        other: OtherKeys,
    },
}

/// A layout a later release wrote: a key at the top, in a pane and in a
/// known variant's data, a variant this release doesn't know, and one it
/// knows that is malformed.
fn later_layout() -> Value {
    json!({
        "version": 3,
        "panes": [
            { "name": "shell", "kind": "terminal", "zoom": 2 },
            { "name": "page", "kind": "browser" },
            { "name": "notes", "kind": { "viewer": { "path": 7 } } },
            { "name": "readme", "kind": { "viewer": { "path": "README.md" } } },
            { "name": "guide", "kind": { "viewer": { "path": "README.md", "line": 4 } } }
        ],
        "theme": { "dark": true }
    })
}

#[test]
fn a_text_file_rewritten_keeps_the_keys_and_values_this_release_cannot_read() {
    let written = later_layout();
    let mut layout: Layout = read_json(&written.to_string(), &[]).unwrap();
    layout.panes[0].name = "renamed".into();
    let mut expected = written;
    expected["panes"][0]["name"] = json!("renamed");
    expected["required"] = json!([]);
    assert_eq!(serde_json::to_value(&layout).unwrap(), expected);
}

#[test]
fn a_value_this_release_cannot_read_is_never_read_as_known() {
    let layout: Layout = read_json(&later_layout().to_string(), &[]).unwrap();
    let kinds: Vec<Option<&PaneKind>> = layout.panes.iter().map(|pane| pane.kind.known()).collect();
    let readme = PaneKind::Viewer { path: "README.md".into(), other: OtherKeys::default() };
    assert_eq!(kinds[..4], [Some(&PaneKind::Terminal), None, None, Some(&readme)]);
    assert!(matches!(kinds[4], Some(PaneKind::Viewer { path, .. }) if path == "README.md"), "{:?}", kinds[4]);
}

#[test]
fn a_text_file_requiring_a_feature_this_release_lacks_is_refused_before_the_rest_is_read() {
    let mut needs = later_layout();
    needs["required"] = json!(["tabs", "splits"]);
    needs["version"] = json!("not a number");
    let refused = read_json::<Layout>(&needs.to_string(), &["splits"]).unwrap_err();
    assert_eq!(refused, NotRead::NeedsFeatures(NeedsFeatures { lacking: vec!["tabs".into()] }));
    let malformed = read_json::<Layout>(&needs.to_string(), &["tabs", "splits"]).unwrap_err();
    assert!(matches!(malformed, NotRead::Malformed(_)), "with every feature known, read as it is: {malformed:?}");
}

/// `numbers`, keys this release doesn't know at the top of a layout, as a
/// rewrite writes them back.
fn numbers_rewritten(numbers: &str) -> String {
    let text = format!(r#"{{"version": 3, "panes": [], {numbers}}}"#);
    let layout: Layout = read_json(&text, &[]).unwrap();
    serde_json::to_string(&layout).unwrap()
}

#[test]
fn a_number_within_the_rule_for_text_files_comes_back_exactly() {
    // Default float parsing reads this one, as serde_json writes it, one
    // bit off.
    let float = "1.0715660391465826e-75";
    let integers = format!(r#""most": {}, "least": {}"#, u64::MAX, i64::MIN);
    let rewritten = numbers_rewritten(&format!(r#""ratio": {float}, {integers}"#));
    for kept in [format!(r#""ratio":{float}"#), format!(r#""most":{}"#, u64::MAX), format!(r#""least":{}"#, i64::MIN)] {
        assert!(rewritten.contains(&kept), "{kept} in {rewritten}");
    }
}

#[test]
fn an_integer_past_64_bits_outside_the_rule_comes_back_as_a_float() {
    let rewritten = numbers_rewritten(r#""past": 18446744073709551616"#);
    assert!(rewritten.contains(r#""past":1.8446744073709552e+19"#), "{rewritten}");
}
