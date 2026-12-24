use super::to_holder;
use crate::holder::{ToHolder, checked as own};
use crate::wire::yori::holder::m1 as wire;
use std::fmt;

type Read<Value> = Result<Value, String>;

const MAX_PATH: usize = 4096;
const MAX_ARGUMENTS: usize = 64;
const MAX_COMMAND: usize = 16 << 10;

#[cfg(test)]
mod tests;

impl fmt::Debug for wire::Spawn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Spawn([redacted])")
    }
}

impl fmt::Debug for wire::CheckedSpawn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CheckedSpawn([redacted])")
    }
}

pub(super) fn spawn_to(spawn: own::Spawn, checks: own::CheckedSpawn) -> wire::CheckedSpawn {
    wire::CheckedSpawn {
        spawn: Some(wire::Spawn {
            id: spawn.id,
            name: spawn.name,
            command: spawn.command,
            argv: Some(wire::Argv { args: spawn.argv.into_iter().map(String::into_bytes).collect() }),
            cwd: Some(spawn.cwd.into_bytes()),
            env: to_holder::variables(spawn.env),
            cols: spawn.cols.into(),
            rows: spawn.rows.into(),
        }),
        source: Some(wire::SourceProcessCheck {
            session: checks.source.session,
            session_started: checks.source.session_started,
            group: checks.source.group,
            started: checks.source.started,
            image: checks.source.image.bytes().to_vec(),
        }),
        directory: Some(wire::DirectoryIdentity { device: checks.directory.device, inode: checks.directory.inode }),
        command: Some(command_to(checks.command)),
        fork_observation: checks.fork_observation.map(|binding| binding.bytes().to_vec()),
    }
}

pub(super) fn spawn_from(checked: wire::CheckedSpawn) -> Read<ToHolder> {
    let spawn = program_from(required(checked.spawn)?)?;
    let source = source_from(required(checked.source)?)?;
    let directory = required(checked.directory)?;
    let command = command_from(required(checked.command)?)?;
    let fork_observation = checked.fork_observation.map(|binding| fingerprint(&binding)).transpose()?;
    let checks = own::CheckedSpawn {
        source,
        directory: own::DirectoryIdentity { device: directory.device, inode: directory.inode },
        command,
        fork_observation,
    };
    Ok(ToHolder::SpawnChecked { spawn, checks: Box::new(checks) })
}

fn source_from(process: wire::SourceProcessCheck) -> Read<own::SourceProcessCheck> {
    if process.session == 0 || process.group == 0 {
        return Err(invalid());
    }
    Ok(own::SourceProcessCheck {
        session: process.session,
        session_started: process.session_started,
        group: process.group,
        started: process.started,
        image: fingerprint(&process.image)?,
    })
}

fn program_from(program: wire::Spawn) -> Read<own::Spawn> {
    let ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows } = to_holder::spawn(program)? else {
        unreachable!("spawn conversion returns Spawn")
    };
    let argv = required(argv)?;
    let cwd = required(cwd)?;
    let (executable, arguments) = argv.split_first().ok_or_else(invalid)?;
    if !valid_command(executable, arguments) || !valid_spawn_bounds(id, cols, rows, &cwd) {
        return Err(invalid());
    }
    Ok(own::Spawn { id, name, command, argv, cwd, env, cols, rows })
}

fn valid_spawn_bounds(id: u64, cols: u16, rows: u16, cwd: &str) -> bool {
    id != 0 && cols != 0 && rows != 0 && absolute_path(cwd)
}

fn valid_command(executable: &str, arguments: &[String]) -> bool {
    if !absolute_path(executable) || arguments.len() > MAX_ARGUMENTS {
        return false;
    }
    if arguments.iter().any(|arg| arg.len() > MAX_PATH || arg.contains('\0')) {
        return false;
    }
    executable.len() + arguments.iter().map(String::len).sum::<usize>() <= MAX_COMMAND
}

fn absolute_path(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_PATH && !path.contains('\0')
}

fn command_to(command: own::InstalledCommandCheck) -> wire::InstalledCommandCheck {
    wire::InstalledCommandCheck {
        device: command.device,
        inode: command.inode,
        length: command.length,
        modified_seconds: command.modified.0,
        modified_nanos: command.modified.1,
        changed_seconds: command.changed.0,
        changed_nanos: command.changed.1,
        mode: command.mode,
    }
}

fn command_from(command: wire::InstalledCommandCheck) -> Read<own::InstalledCommandCheck> {
    if !(0..1_000_000_000).contains(&command.modified_nanos) || !(0..1_000_000_000).contains(&command.changed_nanos) {
        return Err(invalid());
    }
    Ok(own::InstalledCommandCheck {
        device: command.device,
        inode: command.inode,
        length: command.length,
        modified: (command.modified_seconds, command.modified_nanos),
        changed: (command.changed_seconds, command.changed_nanos),
        mode: command.mode,
    })
}

fn required<Value>(value: Option<Value>) -> Read<Value> {
    value.ok_or_else(invalid)
}

fn fingerprint(bytes: &[u8]) -> Read<own::Fingerprint> {
    own::Fingerprint::read(bytes).map_err(|_| invalid())
}

fn invalid() -> String {
    "invalid checked holder request".into()
}
