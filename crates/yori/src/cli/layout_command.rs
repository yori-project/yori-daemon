//! Presentation of local window layouts and app diagnostics.

use crate::layout::{self, Source};
use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Args)]
pub(crate) struct LayoutArgs {
    /// Print one JSON object.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Show built-in and custom layouts and which one the app is showing.
    List,
    /// Print the layout authoring guide.
    Guide {
        /// Print only the guide path without reading the file.
        #[arg(long)]
        path: bool,
    },
    /// Check a custom layout by name or a draft JSON file.
    Check { name_or_path: String },
    /// Ask the running Yori app to switch to a named layout.
    Switch { name: String },
}

impl LayoutArgs {
    pub(crate) async fn run(self) -> Result<()> {
        let reply = match self.action.ask().await {
            Ok(reply) => reply,
            Err(e) => {
                if self.json {
                    println!("{}", json!({"ok":false,"error":format!("{e:#}")}));
                }
                return Err(e);
            }
        };
        if self.json {
            println!("{reply}");
        }
        if reply["ok"] == false {
            bail!("{}", diagnostic(&reply));
        }
        if !self.json {
            self.action.print(&reply);
        }
        Ok(())
    }
}

impl Action {
    async fn ask(&self) -> Result<Value> {
        match self {
            Self::List => Ok(layout::list().await?.reply),
            Self::Guide { path: true } => layout::guide_paths().await,
            Self::Guide { path: false } => layout::guide().await,
            Self::Check { name_or_path } => {
                let source = if name_or_path.ends_with(".json") || Path::new(name_or_path).is_absolute() {
                    Source::Path(name_or_path.clone())
                } else {
                    Source::Name(name_or_path.clone())
                };
                layout::check(source).await
            }
            Self::Switch { name } => layout::switch(name).await,
        }
    }

    fn print(&self, reply: &Value) {
        match self {
            Self::List => {
                println!("Showing: {}", reply["showing"].as_str().unwrap_or("unknown (app offline)"));
                println!("Built-in: {}", names(&reply["built_in"]));
                println!("Custom: {}", names(&reply["custom"]));
                println!("Layouts: {}", display(&reply["dir"]));
                println!("Guide: {}", display(&reply["guide"]));
                println!("Schema: {}", display(&reply["schema"]));
            }
            Self::Guide { path: true } => println!("{}", display(&reply["path"])),
            Self::Guide { path: false } => print!("{}", display(&reply["text"])),
            Self::Check { .. } => println!("layout check passed{}", notices(reply)),
            Self::Switch { name } => println!("switched to {name}"),
        }
    }
}

fn names(values: &Value) -> String {
    values.as_array().into_iter().flatten().map(display).collect::<Vec<_>>().join(", ")
}

fn display(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

fn diagnostic(reply: &Value) -> String {
    let mut message = reply["error"].as_str().unwrap_or("Yori app refused the request").to_owned();
    for key in ["path", "line", "column"] {
        if !reply[key].is_null() && reply[key] != "" {
            message.push_str(&format!(" ({key} {})", display(&reply[key])));
        }
    }
    message.push_str(&notices(reply));
    message
}

fn notices(reply: &Value) -> String {
    let mut message = String::new();
    for notice in reply["notices"].as_array().into_iter().flatten() {
        message.push_str(&format!("\n{}", display(notice)));
    }
    if let Some(count) = reply["more_notices"].as_u64().filter(|&n| n > 0) {
        let noun = if count == 1 { "notice" } else { "notices" };
        message.push_str(&format!("\n{count} more {noun}"));
    }
    message
}
