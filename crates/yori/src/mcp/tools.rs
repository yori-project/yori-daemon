//! This list is also the dispatch allowlist.

use serde_json::{Value, json};

pub(super) fn list(orchestrate: bool) -> Vec<Value> {
    let text = json!({"type":"string"});
    let position = json!({"type":"integer","minimum":1,"maximum":u32::MAX});
    let placement = json!({"type":"string","enum":["split","tab"]});
    let flag = json!({"type":"boolean"});
    let mut tools = vec![
        tool(
            "open_file",
            "Ask listening apps to show an absolute file path. Positions start at one.",
            json!({"path":text,"line":position,"end_line":position,"column":position,"placement":placement,"focus":flag}),
            &["path"],
            Effect::Display,
        ),
        tool(
            "open_changes",
            "Ask listening apps to show Changes for an absolute folder and optional absolute file.",
            json!({"folder":text,"file":text,"placement":placement,"focus":flag}),
            &["folder"],
            Effect::Display,
        ),
        tool("list_agents", "List agents on this machine.", json!({}), &[], Effect::Read),
        tool("list_ports", "List listening TCP ports on this machine.", json!({}), &[], Effect::Read),
        tool("list_layouts", "List window layouts and the layout showing in Yori.", json!({}), &[], Effect::Read),
        tool(
            "layout_guide",
            "Read the window layout guide and optionally the layout JSON schema.",
            json!({"schema":flag}),
            &[],
            Effect::Read,
        ),
        tool(
            "read_layout",
            "Read a custom or built-in layout's JSON text by name.",
            json!({"name":text}),
            &["name"],
            Effect::Read,
        ),
        tool(
            "write_layout",
            "Validate and write a custom layout JSON file on the connected Yori app. Built-in names are read-only.",
            json!({"name":text,"text":text}),
            &["name", "text"],
            Effect::Write,
        ),
        check_layout(&text),
        tool(
            "switch_layout",
            "Ask the connected Yori app to switch window layouts.",
            json!({"name":text}),
            &["name"],
            Effect::SwitchLayout,
        ),
    ];
    if orchestrate {
        tools.extend(orchestration(text, flag));
    }
    tools
}

fn check_layout(text: &Value) -> Value {
    let mut check = tool(
        "check_layout",
        "Check one custom layout by name, absolute path or JSON text. Only a partial check is possible offline.",
        json!({"name":text,"path":text,"text":text}),
        &[],
        Effect::Read,
    );
    check["inputSchema"]["minProperties"] = json!(1);
    check["inputSchema"]["maxProperties"] = json!(1);
    check
}

fn orchestration(text: Value, flag: Value) -> [Value; 5] {
    let strings = json!({"type":"array","items":text,"minItems":1});
    [
        tool(
            "run_helper",
            "Start a helper with an argument array and optional absolute cwd.",
            json!({"command":strings,"cwd":text,"name":text}),
            &["command"],
            Effect::Execute,
        ),
        tool(
            "read_terminal",
            "Read a terminal screen.",
            json!({"terminal":text,"history":{"type":"integer","minimum":0}}),
            &["terminal"],
            Effect::Read,
        ),
        tool(
            "send_text",
            "Type literal text, pressing Enter by default.",
            json!({"terminal":text,"text":text,"enter":flag}),
            &["terminal", "text"],
            Effect::Execute,
        ),
        tool(
            "send_keys",
            "Press named keys.",
            json!({"terminal":text,"keys":strings}),
            &["terminal", "keys"],
            Effect::Execute,
        ),
        tool(
            "wait_terminal",
            "Wait up to 45 seconds. Wait again if still_running.",
            json!({"terminal":text,"timeout":{"type":"integer","minimum":1}}),
            &["terminal"],
            Effect::Read,
        ),
    ]
}

#[derive(PartialEq)]
enum Effect {
    Display,
    Read,
    SwitchLayout,
    Write,
    Execute,
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str], effect: Effect) -> Value {
    let execute = effect == Effect::Execute;
    let destructive = matches!(effect, Effect::Execute | Effect::Write);
    let read_only = matches!(effect, Effect::Read | Effect::Display);
    json!({"name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":read_only,"destructiveHint":destructive,"idempotentHint":effect==Effect::Read,"openWorldHint":execute}})
}
