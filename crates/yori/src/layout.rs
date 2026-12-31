//! Window layout operations shared by the command line and MCP.
//! The local app owns full validation and switching.

mod app;
mod files;
mod paths;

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

pub(crate) async fn list() -> Result<Listing> {
    if let Some(reply) = app_listing().await? {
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

async fn app_listing() -> Result<Option<Value>> {
    let Some(reply) = app::ask(json!({"cmd":"layouts"})).await? else {
        return Ok(None);
    };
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
pub(crate) async fn guide_paths() -> Result<Value> {
    match app_listing().await? {
        Some(reply) if reply["ok"] == false => Ok(reply),
        Some(reply) => Ok(json!({"path":reply["guide"],"schema_path":reply["schema"]})),
        None => {
            let local = LocalPaths::find()?;
            Ok(json!({"path":local.guide,"schema_path":local.schema}))
        }
    }
}

/// Return the entire guide, preserving its line endings.
pub(crate) async fn guide() -> Result<Value> {
    let mut reply = guide_paths().await?;
    if reply["ok"] == false {
        return Ok(reply);
    }
    spawn_blocking(move || {
        let path = Path::new(reply["path"].as_str().context("missing guide path")?);
        let text = files::read_path(path).map_err(|e| {
            if e.downcast_ref::<std::io::Error>().is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) {
                e.context("launch Yori to create the layout guide")
            } else {
                e.context(format!("reading {}", path.display()))
            }
        })?;
        reply["text"] = Value::String(text);
        Ok(reply)
    })
    .await?
}

/// Let the app resolve names in its own configuration. Drafts keep their original text.
pub(crate) async fn check(source: Source) -> Result<Value> {
    let text = match source {
        Source::Name(name) => return check_named(name).await,
        Source::Path(path) => {
            spawn_blocking(move || files::read_path(Path::new(&path)).with_context(|| format!("reading {path}")))
                .await??
        }
        Source::Text(text) => text,
    };
    match app::ask(json!({"cmd":"check-layout","text":text})).await? {
        Some(reply) => check_reply(reply),
        None => Ok(spawn_blocking(move || partial_check(&text)).await?),
    }
}

async fn check_named(name: String) -> Result<Value> {
    ensure!(files::valid_name(&name), "expected a single layout name");
    if let Some(reply) = app::ask(json!({"cmd":"check-layout","name":name})).await? {
        return check_reply(reply);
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
pub(crate) async fn switch(name: &str) -> Result<Value> {
    ensure!(files::valid_name(name), "expected a single layout name");
    app::ask(json!({"cmd":"do","command":"layout.switch","args":[name]}))
        .await?
        .context("launch Yori to switch window layouts")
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
