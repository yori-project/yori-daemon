//! Window layout operations shared by the command line and MCP.
//! Routes through the generic daemon App Bridge (reaching local or remote
//! attached Yori apps) with clean fallback to the local `app.sock` and files.

mod app;
pub(crate) mod files;
mod paths;

use crate::app_bridge::{self, BridgeOutcome, Via};
use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::task::spawn_blocking;

const BUILT_INS: [&str; 7] = ["yori", "focus", "agents", "scene", "zen-cockpit", "command-deck", "glass"];
const PARTIAL: &str = "partial check only, launch Yori for full validation";

/// Externally tagged so an MCP call must supply exactly one source.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    Name(String),
    Path(String),
    Text(String),
}

/// Keep the live reply intact for the CLI. Only MCP adds the connection status.
pub(crate) struct Listing {
    pub(crate) reply: Value,
    pub(crate) app_running: bool,
}

pub(crate) async fn list(via: Via<'_>) -> Result<Listing> {
    if let Some(reply) = app_listing(via).await? {
        return Ok(Listing { reply, app_running: true });
    }
    spawn_blocking(|| {
        let local = LocalPaths::find()?;
        let custom = files::custom(&local.dir)?;
        let reply = json!({"ok":true,"app_running":false,"showing":null,
            "dir":local.dir,"guide":local.guide,"schema":local.schema,
            "built_in":BUILT_INS,"custom":custom});
        Ok(Listing { reply, app_running: false })
    })
    .await?
}

async fn app_listing(via: Via<'_>) -> Result<Option<Value>> {
    let reply = match app_bridge::try_call(via, "layout.list", &json!({})).await? {
        BridgeOutcome::Answered(reply) => Some(reply),
        BridgeOutcome::Fallback(legacy_err) => match app::ask(json!({"cmd":"layouts"})).await? {
            Some(reply) => Some(reply),
            None => legacy_err.map(|e| json!({"ok": false, "error": e})),
        },
    };
    let Some(reply) = reply else { return Ok(None) };
    if reply["ok"] == true {
        ensure!(reply["guide"].is_string() && reply["schema"].is_string(), "missing layout paths in Yori app reply");
    }
    Ok(Some(reply))
}

struct LocalPaths {
    dir: PathBuf,
    guide: PathBuf,
    schema: PathBuf,
}

impl LocalPaths {
    fn find() -> Result<Self> {
        let dir = paths::layouts()?;
        ensure!(dir.to_str().is_some(), "layouts path is not UTF-8");
        Ok(Self { guide: dir.join("guide-1.md"), schema: dir.join("layout-schema-1.json"), dir })
    }
}

/// Finding the guide must work before it has been written.
pub(crate) async fn guide_paths(via: Via<'_>) -> Result<Value> {
    match app_listing(via).await? {
        Some(reply) if reply["ok"] == false => Ok(reply),
        Some(reply) => Ok(json!({"ok":true,"path":reply["guide"],"schema_path":reply["schema"]})),
        None => local_guide_paths(),
    }
}

fn local_guide_paths() -> Result<Value> {
    let local = LocalPaths::find()?;
    Ok(json!({"ok":true,"path":local.guide,"schema_path":local.schema}))
}

/// Return the layout guide (and optionally schema JSON), preferring the live
/// app bridge so remote agents receive the connected desktop app's guide.
pub(crate) async fn guide(via: Via<'_>, include_schema: bool) -> Result<Value> {
    let legacy_err = match app_bridge::try_call(via, "layout.guide", &json!({"schema": include_schema})).await? {
        BridgeOutcome::Answered(reply) => return Ok(reply),
        BridgeOutcome::Fallback(err) => err,
    };
    let reply = match app::ask(json!({"cmd":"layouts"})).await? {
        Some(reply) if reply["ok"] == false => return Ok(reply),
        Some(reply) => json!({"ok":true,"path":reply["guide"],"schema_path":reply["schema"]}),
        None => {
            if let Some(err) = legacy_err {
                return Ok(json!({"ok": false, "error": err}));
            }
            local_guide_paths()?
        }
    };
    spawn_blocking(move || read_local_guide(reply, include_schema)).await?
}

fn read_local_guide(mut reply: Value, include_schema: bool) -> Result<Value> {
    let path = Path::new(reply["path"].as_str().context("missing guide path")?);
    let text = files::read_path(path).map_err(|e| guide_read_err(e, path))?;
    reply["text"] = Value::String(text);
    if include_schema {
        let schema_path = Path::new(reply["schema_path"].as_str().context("missing schema path")?);
        let schema = files::read_path(schema_path).with_context(|| format!("reading {}", schema_path.display()))?;
        reply["schema"] = Value::String(schema);
    }
    Ok(reply)
}

fn guide_read_err(error: anyhow::Error, path: &Path) -> anyhow::Error {
    if error.downcast_ref::<std::io::Error>().is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) {
        error.context("launch Yori to create the layout guide")
    } else {
        error.context(format!("reading {}", path.display()))
    }
}

/// Read a custom or built-in layout's JSON text by name.
pub(crate) async fn read(via: Via<'_>, name: &str) -> Result<Value> {
    ensure!(files::valid_name(name), "expected a single layout name");
    let legacy_err = match app_bridge::try_call(via, "layout.read", &json!({"name": name})).await? {
        BridgeOutcome::Answered(reply) => return Ok(reply),
        BridgeOutcome::Fallback(err) => err,
    };
    let owned = name.to_owned();
    let local = spawn_blocking(move || files::named(&owned)).await?;
    match local {
        Ok(text) => Ok(json!({"ok":true,"name":name,"built_in":false,"text":text})),
        Err(_) if legacy_err.is_some() => Ok(json!({"ok":false,"error":legacy_err.unwrap()})),
        Err(e) => Err(e.context(format!("reading layout {name:?}"))),
    }
}

/// Validate and atomically write a custom layout JSON file on the connected app
/// through the single generic App Bridge.
pub(crate) async fn write(via: Via<'_>, name: &str, text: String) -> Result<Value> {
    ensure!(files::valid_name(name), "expected a single layout name");
    let legacy_err = match app_bridge::try_call(via, "layout.write", &json!({"name": name, "text": text})).await? {
        BridgeOutcome::Answered(reply) => return Ok(reply),
        BridgeOutcome::Fallback(err) => err,
    };
    match legacy_err {
        Some(err) => Ok(json!({"ok": false, "error": err})),
        None => anyhow::bail!("launch or connect Yori to write window layouts"),
    }
}

/// Let the app resolve names in its own configuration. Drafts keep their original text.
pub(crate) async fn check(via: Via<'_>, source: Source) -> Result<Value> {
    let text = match source {
        Source::Name(name) => return check_named(via, name).await,
        Source::Path(path) => {
            spawn_blocking(move || files::read_path(Path::new(&path)).with_context(|| format!("reading {path}")))
                .await??
        }
        Source::Text(text) => text,
    };
    check_text(via, text).await
}

async fn check_text(via: Via<'_>, text: String) -> Result<Value> {
    let legacy_err = match app_bridge::try_call(via, "layout.check", &json!({"text": text})).await? {
        BridgeOutcome::Answered(reply) => return check_reply(reply),
        BridgeOutcome::Fallback(err) => err,
    };
    if let Some(reply) = app::ask(json!({"cmd":"check-layout","text":text})).await? {
        return check_reply(reply);
    }
    if let Some(err) = legacy_err {
        return Ok(json!({"ok": false, "error": err}));
    }
    Ok(spawn_blocking(move || partial_check(&text)).await?)
}

async fn check_named(via: Via<'_>, name: String) -> Result<Value> {
    ensure!(files::valid_name(&name), "expected a single layout name");
    let legacy_err = match app_bridge::try_call(via, "layout.check", &json!({"name": name})).await? {
        BridgeOutcome::Answered(reply) => return check_reply(reply),
        BridgeOutcome::Fallback(err) => err,
    };
    if let Some(reply) = app::ask(json!({"cmd":"check-layout","name":name})).await? {
        return check_reply(reply);
    }
    if let Some(err) = legacy_err {
        return Ok(json!({"ok": false, "error": err}));
    }
    spawn_blocking(move || {
        let text = files::named(&name).with_context(|| format!("reading layout {name:?}"))?;
        Ok(partial_check(&text))
    })
    .await?
}

fn check_reply(reply: Value) -> Result<Value> {
    if reply["ok"] == true {
        ensure!(reply["notices"].is_array(), "missing validation notices in Yori app reply");
    }
    Ok(reply)
}

fn partial_check(text: &str) -> Value {
    let mut reply = match serde_json::from_str::<Value>(text) {
        Err(e) => json!({"ok":false,"error":e.to_string(),"line":e.line(),"column":e.column()}),
        Ok(layout) if layout["format"] != 1 => json!({"ok":false,"error":"expected a layout object with format 1"}),
        Ok(layout) if !layout["root"]["type"].is_string() => {
            json!({"ok":false,"error":"expected a root object with a string type","path":"root.type"})
        }
        Ok(_) => json!({"ok":true}),
    };
    reply["notices"] = json!([PARTIAL]);
    reply
}

/// Ask once. A lost reply may follow an applied switch.
pub(crate) async fn switch(via: Via<'_>, name: &str) -> Result<Value> {
    ensure!(files::valid_name(name), "expected a single layout name");
    let legacy_err = match app_bridge::try_call(via, "layout.switch", &json!({"name": name})).await? {
        BridgeOutcome::Answered(reply) => return Ok(reply),
        BridgeOutcome::Fallback(err) => err,
    };
    if let Some(reply) = app::ask(json!({"cmd":"do","command":"layout.switch","args":[name]})).await? {
        return Ok(reply);
    }
    match legacy_err {
        Some(err) => Ok(json!({"ok": false, "error": err})),
        None => anyhow::bail!("launch Yori to switch window layouts"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_check_only_knows_the_envelope() {
        for invalid in [
            "null",
            "[]",
            "{}",
            r#"{"format":"1","root":{"type":"x"}}"#,
            r#"{"format":1,"root":[]}"#,
            r#"{"format":1,"root":{"type":true}}"#,
        ] {
            assert_eq!(partial_check(invalid)["ok"], false);
        }
        assert_eq!(partial_check("{\n!")["line"], 2);
        assert_eq!(partial_check(r#"{"format":1,"root":{"type":"unknown"}}"#)["ok"], true);
    }

    #[test]
    fn names_are_single_folder_names() {
        for name in ["", " ", ".", "..", "a/b", "a\\b", "x\0y", "/absolute", "draft/"] {
            assert!(!files::valid_name(name), "{name:?}");
        }
        for name in ["a..b", "zen-cockpit", "my draft", "作業"] {
            assert!(files::valid_name(name));
        }
    }
}
