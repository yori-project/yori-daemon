use super::{call, exchange, live_caller};
use crate::layout::{app_reply, live_list};
use serde_json::{Value, json};
use std::fs;

#[test]
fn all_four_tools_use_the_live_app_and_preserve_refusals() {
    let (m, _, token) = live_caller();
    let ask = |name: &str, args: Value, request: Value, reply: Value| {
        let app = app_reply(&m, request, format!("{reply}\n"));
        let replies = exchange(&m, Some(&token), &[], vec![call(1, name, args)]);
        let result = &replies[&1]["result"];
        app.join().unwrap();
        assert_eq!(result["isError"], reply["ok"] == false, "{result}");
        result["structuredContent"].clone()
    };
    let list = json!({"cmd":"layouts"});
    let listing = live_list(&m);
    let listed = ask("list_layouts", json!({}), list.clone(), listing.clone());
    assert_eq!(listed["app_running"], true);
    assert_eq!(listed["showing"], "custom");
    fs::write(m.home.join("live.md"), "live").unwrap();
    let guide = ask("layout_guide", json!({}), list, listing.clone());
    assert_eq!(guide["path"], listing["guide"]);
    assert_eq!(guide["schema_path"], listing["schema"]);
    assert_eq!(guide["text"], "live");
    let request = json!({"cmd":"check-layout","text":"raw\n"});
    let args = json!({"text":"raw\n"});
    let diagnostic = json!({"ok":false,"error":"invalid","path":"root","line":3,"column":1});
    assert_eq!(ask("check_layout", args.clone(), request.clone(), diagnostic.clone()), diagnostic);
    let valid = json!({"ok":true,"notices":["adjusted"]});
    assert_eq!(ask("check_layout", args, request, valid.clone()), valid);
    let named = json!({"cmd":"check-layout","name":"Work"});
    fs::create_dir_all(m.home.join("config/layouts/Work")).unwrap();
    fs::write(m.home.join("config/layouts/Work/layout.json"), "{}").unwrap();
    assert_eq!(ask("check_layout", json!({"name":"Work"}), named, valid.clone()), valid);
    let switch = json!({"cmd":"do","command":"layout.switch","args":["focus"]});
    assert_eq!(ask("switch_layout", json!({"name":"focus"}), switch, json!({"ok":true})), json!({"ok":true}));
}

#[test]
fn offline_tools_accept_one_source_only_and_cannot_switch() {
    let (m, _, token) = live_caller();
    let dir = m.home.join("config/layouts");
    fs::create_dir_all(dir.join("draft")).unwrap();
    fs::write(dir.join("guide-1.md"), "offline").unwrap();
    let file = dir.join("draft/layout.json");
    let draft = r#"{"format":1,"root":{"type":"pane"}}"#;
    fs::write(&file, draft).unwrap();
    let replies = exchange(
        &m,
        Some(&token),
        &[],
        vec![
            call(1, "list_layouts", json!({})),
            call(2, "layout_guide", json!({})),
            call(3, "check_layout", json!({"name":"draft"})),
            call(4, "check_layout", json!({"path":file})),
            call(5, "check_layout", json!({"text":draft})),
            call(6, "check_layout", json!({})),
            call(7, "check_layout", json!({"path":"draft.json"})),
            call(8, "check_layout", json!({"text":draft,"name":"draft"})),
            call(9, "check_layout", json!({"name":"../draft"})),
            call(10, "check_layout", json!({"name":"draft","extra":true})),
            call(11, "switch_layout", json!({"name":"focus"})),
            call(12, "list_layouts", json!({"on":"other"})),
            call(13, "check_layout", json!({"text":draft,"name":null})),
        ],
    );
    for id in 1..=13 {
        assert_eq!(replies[&id]["result"]["isError"], id > 5, "{id}: {}", replies[&id]);
    }
    assert_eq!(replies[&1]["result"]["structuredContent"]["app_running"], false);
    assert_eq!(replies[&2]["result"]["structuredContent"]["text"], "offline");
    for id in 3..=5 {
        assert_eq!(replies[&id]["result"]["structuredContent"]["ok"], true);
    }
}
