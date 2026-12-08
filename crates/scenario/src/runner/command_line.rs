//! An end's scenario runner: list its scenarios, or run some of them (each
//! end's binary is a few lines calling [`command_line`] with its [`End`]). Exit
//! codes: 0 when every run ran and passed, 1 when a run failed, 2 when nothing
//! ran (bad arguments, an unknown id or tag, a program that couldn't be had).
//! When stdout is closed early, it stops starting runs and exits 0 if every
//! finished run passed.
//!
//! Between ends, by names each end gives: `needs` prints what the selected
//! scenarios need here that another end makes ([`Need`]), one name a line,
//! nothing when they need nothing (0, or 2 for bad arguments or an unknown
//! id or tag); `build <name>` makes one of this end's builds for another's
//! runs ([`Build`]) and prints its path alone on stdout (0; 1 when it
//! couldn't be made, saying why on stderr; 2 for bad arguments). An end that
//! gives none hides the command. `fetch <program>` fetches and checks a
//! program the end takes from a release, as a run would when no variable
//! names a build of it, and prints its path alone on stdout (0; 1 when it
//! couldn't be had, saying why on stderr), for recipes; an end that takes
//! none from a release hides it.

use super::programs::{self, Origin, Program};
use super::{RUN_DEADLINE, Selection};
use crate::{EndHooks, Scenario, use_end_hooks};
use anyhow::Result;
use clap::builder::PossibleValuesParser;
use clap::{Args, CommandFactory as _, FromArgMatches as _, Parser, Subcommand};
use std::io::Write as _;
use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::process::ExitCode;

/// What an end gives the core's runner, as data.
pub struct End {
    /// What its runner calls itself, in its errors and its help.
    pub name: &'static str,
    /// Its scenarios.
    pub catalog: fn() -> Vec<&'static Scenario>,
    /// The programs its runs use, and any its recipes only fetch (`fetch`),
    /// which no run needs.
    pub programs: Vec<Program>,
    /// What it does once its programs are ready, before any run, given them
    /// by name (the daemon's end's static Linux build for servers, the app's
    /// end's releases for its run's release host). A failure runs nothing.
    pub before_runs: BeforeRuns,
    /// Its hooks into every world of its runs.
    pub hooks: EndHooks,
    /// What its runs may need that another end makes.
    pub needs: Vec<Need>,
    /// What it makes for another end's runs.
    pub builds: Vec<Build>,
}

/// What an end does before its runs, given the selected scenarios and the
/// programs ready for them by name.
pub type BeforeRuns = fn(&[&'static Scenario], &[(&'static str, PathBuf)]) -> Result<()>;

/// Something an end's runs need that another end makes, which `needs`
/// names when the selected scenarios need it here.
pub struct Need {
    /// Its name, which `needs` prints: `server`.
    pub name: &'static str,
    /// Whether runs of these scenarios here need it.
    pub needed: fn(&[&'static Scenario]) -> bool,
}

/// A build an end makes for another end's runs, which `build <name>` makes.
pub struct Build {
    /// Its name, which `build` takes: `server`.
    pub name: &'static str,
    /// Make it from the end's own source, given by name the programs every
    /// run of the end uses (those needed with no scenario selected), ready
    /// as for a run: its path.
    pub built: fn(&[(&'static str, PathBuf)]) -> Result<PathBuf>,
}

#[derive(Parser)]
#[command(about = "Run Yori's end-to-end scenarios (docs/engineering/scenarios.md)")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show every scenario: its id, tags and story.
    List {
        /// One JSON object per scenario: {id, name, tags, story}.
        #[arg(long)]
        json: bool,
    },
    /// Run the scenarios with these ids, the ones with a tag, or all of them.
    Run(RunArgs),
    /// Say what running these scenarios here needs that another end makes:
    /// one name a line (`server`), nothing when they need nothing.
    Needs(Which),
    /// Make a build another end's runs need, and print its path.
    Build {
        /// Which build (`server`).
        name: String,
    },
    /// Fetch and check a program taken from a release, and print its path.
    Fetch {
        /// Which program (`yori`).
        name: String,
    },
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("which").required(true).args(["ids", "tag", "all"]))]
struct Which {
    /// Catalog ids, like S-004.
    ids: Vec<String>,
    /// The scenarios with this tag, like fast.
    #[arg(long)]
    tag: Option<String>,
    /// Every scenario.
    #[arg(long)]
    all: bool,
}

impl Which {
    fn selection(&self) -> Selection {
        if self.all {
            Selection::All
        } else if let Some(tag) = self.tag.clone() {
            Selection::Tag(tag)
        } else {
            Selection::Ids(self.ids.clone())
        }
    }
}

#[derive(Args)]
struct RunArgs {
    #[command(flatten)]
    which: Which,
    /// Print one JSON object per run on stdout, and nothing else there:
    /// {id, name, passed, seconds, failure?, report_dir?, over_fast_budget?}.
    #[arg(long)]
    json: bool,
    /// Run each selected scenario this many times.
    #[arg(long, default_value = "1")]
    repeat: NonZeroUsize,
    /// How many runs at once. Default: half the CPUs.
    #[arg(long)]
    jobs: Option<NonZeroUsize>,
}

/// Run `end`'s runner with this process's command line.
pub fn command_line(end: End) -> ExitCode {
    use_end_hooks(end.hooks.clone());
    let matches = cli_of(&end).get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
    match cli.command {
        Command::List { json } => list(&(end.catalog)(), json),
        Command::Run(args) => run(&end, args),
        Command::Needs(which) => needs(&end, &which),
        Command::Build { name } => build(&end, &name),
        Command::Fetch { name } => fetch(&end, &name),
    }
}

/// The command line `end`'s runner takes: `build` takes only its builds'
/// names and `fetch` only the programs it takes from a release, and
/// `needs`, `build` and `fetch` are hidden when it has none.
fn cli_of(end: &End) -> clap::Command {
    let builds: Vec<&'static str> = end.builds.iter().map(|b| b.name).collect();
    let released: Vec<&'static str> = end.programs.iter().filter(|p| released(p).is_some()).map(|p| p.name).collect();
    let no_needs = end.needs.is_empty();
    let only = |names: Vec<&'static str>| {
        move |c: clap::Command| {
            c.hide(names.is_empty()).mut_arg("name", |a| a.value_parser(PossibleValuesParser::new(names)))
        }
    };
    Cli::command()
        .name(end.name)
        .mut_subcommand("needs", |c| c.hide(no_needs))
        .mut_subcommand("build", only(builds))
        .mut_subcommand("fetch", only(released))
}

/// The release `program` is taken from, if it is.
fn released(program: &Program) -> Option<&super::Release> {
    match &program.origin {
        Origin::Released(release) => Some(release),
        Origin::Built(_) => None,
    }
}

fn list(all: &[&'static Scenario], json: bool) -> ExitCode {
    let lines = if json { all.iter().map(|s| super::list_json_line(s)).collect() } else { super::list_lines(all) };
    let mut out = std::io::stdout();
    for line in lines {
        // A reader that went away (`| head`) ends the list quietly.
        if writeln!(out, "{line}").is_err() {
            break;
        }
    }
    ExitCode::SUCCESS
}

/// Print the names of `end`'s needs the scenarios `which` selects need here.
fn needs(end: &End, which: &Which) -> ExitCode {
    let scenarios = match super::select(&(end.catalog)(), &which.selection()) {
        Ok(s) => s,
        Err(e) => return nothing_ran(end, &e),
    };
    for need in end.needs.iter().filter(|need| (need.needed)(&scenarios)) {
        println!("{}", need.name);
    }
    ExitCode::SUCCESS
}

/// Make `end`'s build called `name` and print its path.
fn build(end: &End, name: &str) -> ExitCode {
    let build = end.builds.iter().find(|b| b.name == name).expect("the command line takes only the end's builds");
    match programs::prepare(&end.programs, &[]).and_then(|ready| (build.built)(&ready)) {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}: couldn't build {name}: {e:#}", end.name);
            ExitCode::FAILURE
        }
    }
}

/// Fetch `end`'s program called `name` from its release and print its path.
fn fetch(end: &End, name: &str) -> ExitCode {
    let release = end
        .programs
        .iter()
        .find(|p| p.name == name)
        .and_then(released)
        .expect("the command line takes only the programs the end takes from a release");
    match release.program() {
        Ok((path, _)) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}: couldn't fetch {name}: {e:#}", end.name);
            ExitCode::FAILURE
        }
    }
}

fn run(end: &End, args: RunArgs) -> ExitCode {
    let scenarios = match super::select(&(end.catalog)(), &args.which.selection()) {
        Ok(s) => s,
        Err(e) => return nothing_ran(end, &e),
    };
    let ready = match programs::prepare(&end.programs, &scenarios) {
        Ok(ready) => ready,
        Err(e) => return nothing_ran(end, &e),
    };
    if let Err(e) = (end.before_runs)(&scenarios, &ready) {
        return nothing_ran(end, &e);
    }
    if runs_passed(end, &scenarios, &args) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Run `scenarios` as `args` say: whether every run passed, and nothing of
/// Yori's appeared in the real runtime folder meanwhile.
fn runs_passed(end: &End, scenarios: &[&'static Scenario], args: &RunArgs) -> bool {
    let jobs = args.jobs.map_or_else(super::default_jobs, NonZeroUsize::get);
    // Scenarios use their scratch homes only: nothing of Yori's may appear
    // in the real runtime folder while they run.
    let runtime = super::real_runtime_dir().map(|dir| {
        let before = super::yori_entries(&dir);
        (dir, before)
    });
    let (mut stdout, mut stderr) = (std::io::stdout(), std::io::stderr());
    // Only a single run shows a pass's folder in the human output.
    let single = super::is_single_run(scenarios.len(), args.repeat.get());
    let summary = super::run_many(scenarios, args.repeat.get(), jobs, RUN_DEADLINE, crate::run, |o, tally| {
        // With --json, stdout is only the JSON lines; people read stderr.
        // If stdout goes away (`| head`), stop starting runs.
        let human = super::human_line(o, tally, single);
        let wrote = if args.json {
            let _ = writeln!(stderr, "{human}");
            writeln!(stdout, "{}", super::json_line(o, tally))
        } else {
            writeln!(stdout, "{human}")
        };
        // A `fast` scenario over its time budget is flagged, not failed.
        if let Some(slow) = super::fast_budget_line(o, tally) {
            let _ = writeln!(stderr, "{slow}");
        }
        if wrote.is_err() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    });
    let text = super::human_summary(&summary);
    let _ = if args.json || summary.stopped { writeln!(stderr, "{text}") } else { writeln!(stdout, "{text}") };
    // A pending run (waiting for another task's work) fails nothing.
    let passed = if summary.stopped { summary.failed() == 0 } else { summary.all_passed() };
    passed && runtime.is_none_or(|(dir, before)| nothing_added(end, &dir, &before))
}

/// Whether the runs made nothing of Yori's in the real runtime folder `dir`
/// that wasn't there `before`; what they made, said on stderr.
fn nothing_added(end: &End, dir: &std::path::Path, before: &std::collections::BTreeSet<PathBuf>) -> bool {
    let added = super::added_to_runtime(dir, before);
    if !added.is_empty() {
        let mut stderr = std::io::stderr();
        let _ = writeln!(stderr, "{}: the runs made these in the real runtime folder {}:", end.name, dir.display());
        for path in added.iter().take(20) {
            let _ = writeln!(stderr, "  {}", path.display());
        }
    }
    added.is_empty()
}

fn nothing_ran(end: &End, e: &anyhow::Error) -> ExitCode {
    eprintln!("{}: {e:#}", end.name);
    ExitCode::from(2)
}
