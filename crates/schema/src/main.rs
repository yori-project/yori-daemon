//! `yori-schema`, run in the folder of a repository's `schemas.toml`:
//!
//!   yori-schema generate    write each schema folder's generated Rust and
//!                           descriptors, and the capability constants
//!   yori-schema check       refuse generated files that aren't what their
//!                           sources make, and any change since the
//!                           baseline that isn't an addition within its
//!                           major
//!   yori-schema baseline    make the schemas and capabilities as they are
//!                           now the baseline (at each release)

use std::path::Path;
use std::process::ExitCode;

use yori_schema::{CONFIG_FILE, Config};

const USAGE: &str = "usage: yori-schema generate | check | baseline (in the folder of schemas.toml)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [command @ ("generate" | "check" | "baseline")] => *command,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(command) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("yori-schema {command}: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: &str) -> anyhow::Result<ExitCode> {
    let config = Config::read(Path::new(CONFIG_FILE))?;
    match command {
        "generate" => yori_schema::generate(&config)?,
        "baseline" => yori_schema::write_baseline(&config)?,
        _ => return check(&config),
    }
    Ok(ExitCode::SUCCESS)
}

fn check(config: &Config) -> anyhow::Result<ExitCode> {
    let breaches = yori_schema::check(config)?;
    if breaches.is_empty() {
        println!("yori-schema check: generated files current; every change since the baseline an addition");
        return Ok(ExitCode::SUCCESS);
    }
    for breach in &breaches {
        eprintln!("{breach}");
    }
    eprintln!("yori-schema check: {} refused", breaches.len());
    Ok(ExitCode::FAILURE)
}
