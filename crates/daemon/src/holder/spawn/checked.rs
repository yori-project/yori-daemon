use crate::holder::checked_command;
use crate::holder::checked_folder::CheckedFolder;
use crate::holder::program::{kept_chat, source::ProcessSnapshot};
use crate::holder::sweep::TokenHash;
use anyhow::{Context as _, Result, ensure};
use std::path::Path;
use yori_proto::holder::checked::CheckedSpawn;

pub(super) fn configure(
    command: &mut std::process::Command,
    argv: Option<&[String]>,
    checks: Option<&CheckedSpawn>,
    cwd: &Path,
    home: Option<&Path>,
) -> Result<()> {
    if let Some(checks) = checks {
        prepare(argv, cwd, checks, home)?.configure(command, cwd)?;
    }
    Ok(())
}

pub(super) fn prepare(
    argv: Option<&[String]>,
    cwd: &Path,
    checks: &CheckedSpawn,
    home: Option<&Path>,
) -> Result<CheckedFolder> {
    let argv = argv.context("a checked launch needs a direct command")?;
    let executable = Path::new(argv.first().context("the command is empty")?);
    ensure!(executable.is_absolute(), "a checked launch needs an absolute executable");
    ensure!(checks.fork_observation.is_some() != checks.handover.is_some(), "invalid checked launch origin");
    let (source, directory) = source_directory(cwd, checks)?;
    if let Some(hash) = checks.fork_observation {
        check_fork(home, TokenHash(*hash.bytes()), &source, &directory, argv)?;
    }
    checked_command::recheck(executable, &checks.command)?;
    source.recheck()?;
    Ok(directory)
}

fn source_directory(cwd: &Path, checks: &CheckedSpawn) -> Result<(ProcessSnapshot, CheckedFolder)> {
    let source = ProcessSnapshot::capture(checks.source.session)?;
    ensure!(source.holder_check() == checks.source, "the checked source process changed");
    let (source_folder, source_directory) = source.folder()?;
    let identity = (checks.directory.device, checks.directory.inode);
    ensure!(Path::new(&source_folder) == cwd && source_directory.identity() == identity, "the checked folder changed");
    let directory = CheckedFolder::open(cwd, identity)?;
    Ok((source, directory))
}

fn check_fork(
    home: Option<&Path>,
    hash: TokenHash,
    source: &ProcessSnapshot,
    directory: &CheckedFolder,
    argv: &[String],
) -> Result<()> {
    let home = home.context("the source has no saved chat observations")?;
    let live = kept_chat::live(home, hash, source.session)?;
    ensure!(
        live.source == *source && live.command == argv && live.directory == *directory,
        "the source agent or its conversation changed"
    );
    Ok(())
}
