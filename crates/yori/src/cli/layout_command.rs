//! Presentation of window layouts (local or bridged to a connected Yori app).

use crate::app_bridge::Via;
use crate::layout::{self, Source};
use anyhow::{Context as _, Result, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::task::spawn_blocking;
use yori_client::Dials;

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
    /// Print the layout authoring guide (or `--schema` for layout-schema-1.json).
    Guide {
        /// Print only the guide path without reading the file.
        #[arg(long)]
        path: bool,
        /// Print layout-schema-1.json instead of guide-1.md.
        #[arg(long, conflicts_with = "path")]
        schema: bool,
    },
    /// Print a custom or built-in layout's JSON.
    Read { name: String },
    /// Validate and write a custom layout JSON from `--file` or stdin.
    Write {
        name: String,
        /// Read JSON from this file instead of stdin.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Check a custom layout by name or a draft JSON file.
    Check { name_or_path: String },
    /// Ask the connected Yori app to switch to a named layout.
    Switch { name: String },
}

impl LayoutArgs {
    pub(crate) async fn run(self, dials: &Dials) -> Result<()> {
        let reply = match self.action.ask(Via::Dials(dials)).await {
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
    async fn ask(&self, via: Via<'_>) -> Result<Value> {
        match self {
            Self::List => Ok(layout::list(via).await?.reply),
            Self::Guide { path: true, .. } => layout::guide_paths(via).await,
            Self::Guide { path: false, schema } => layout::guide(via, *schema).await,
            Self::Read { name } => layout::read(via, name).await,
            Self::Write { name, file } => {
                let text = read_input(file.clone()).await?;
                layout::write(via, name, text).await
            }
            Self::Check { name_or_path } => layout::check(via, check_source(name_or_path)).await,
            Self::Switch { name } => layout::switch(via, name).await,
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
            Self::Guide { path: true, .. } => println!("{}", display(&reply["path"])),
            Self::Guide { schema: true, .. } => print!("{}", display(&reply["schema"])),
            Self::Guide { .. } => print!("{}", display(&reply["text"])),
            Self::Read { .. } => print!("{}", display(&reply["text"])),
            Self::Write { name, .. } => println!("saved layout {name}{}", notices(reply)),
            Self::Check { .. } => println!("layout check passed{}", notices(reply)),
            Self::Switch { name } => println!("switched to {name}"),
        }
    }
}

async fn read_input(file: Option<PathBuf>) -> Result<String> {
    spawn_blocking(move || match file {
        Some(path) => layout::files::read_path(&path).with_context(|| format!("reading {}", path.display())),
        None => layout::files::read_text(std::io::stdin().lock()).context("reading layout JSON from stdin"),
    })
    .await?
}

fn check_source(name_or_path: &str) -> Source {
    if name_or_path.ends_with(".json") || Path::new(name_or_path).is_absolute() {
        Source::Path(name_or_path.to_owned())
    } else {
        Source::Name(name_or_path.to_owned())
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
