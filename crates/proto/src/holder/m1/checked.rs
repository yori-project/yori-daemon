use super::to_holder;
use crate::agent_handover::{Command, Refusal, ReviewedBrief};
use crate::holder::{FromHolder, ToHolder, checked as own};
use crate::wire::yori::holder::m1 as wire;
use std::fmt;

type Read<Value> = Result<Value, String>;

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
        handover: checks.handover.map(origin_to),
    }
}

pub(super) fn spawn_from(checked: wire::CheckedSpawn) -> Read<ToHolder> {
    let spawn = program_from(required(checked.spawn)?)?;
    let source = source_from(required(checked.source)?)?;
    let directory = required(checked.directory)?;
    let command = command_from(required(checked.command)?)?;
    let fork_observation = checked.fork_observation.map(|binding| fingerprint(&binding)).transpose()?;
    let handover = checked.handover.map(origin_from).transpose()?;
    let checks = own::CheckedSpawn {
        source,
        directory: own::DirectoryIdentity { device: directory.device, inode: directory.inode },
        command,
        fork_observation,
        handover,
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
    Command::new(executable.clone(), arguments.to_vec()).map_err(|_| invalid())?;
    if !valid_spawn_bounds(id, cols, rows, &cwd) {
        return Err(invalid());
    }
    Ok(own::Spawn { id, name, command, argv, cwd, env, cols, rows })
}

fn valid_spawn_bounds(id: u64, cols: u16, rows: u16, cwd: &str) -> bool {
    id != 0 && cols != 0 && rows != 0 && cwd.starts_with('/') && cwd.len() <= 4096 && !cwd.contains('\0')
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

pub(super) fn paste_to(paste: own::CheckedPaste) -> wire::CheckedPaste {
    wire::CheckedPaste {
        request: paste.request,
        terminal: paste.terminal,
        origin: Some(origin_to(paste.origin)),
        launch: paste.launch.bytes().to_vec(),
        observed_output: paste.observed_output,
        brief: paste.brief.as_str().into(),
    }
}

pub(super) fn paste_from(paste: wire::CheckedPaste) -> Read<ToHolder> {
    if paste.request == 0 || paste.terminal == 0 {
        return Err(invalid());
    }
    Ok(ToHolder::CheckedPaste(own::CheckedPaste {
        request: paste.request,
        terminal: paste.terminal,
        origin: origin_from(required(paste.origin)?)?,
        launch: fingerprint(&paste.launch)?,
        observed_output: paste.observed_output,
        brief: ReviewedBrief::new(paste.brief).map_err(|_| invalid())?,
    }))
}

fn origin_to(origin: own::HandoverOrigin) -> wire::HandoverOrigin {
    wire::HandoverOrigin { caller: origin.caller, source: origin.source.bytes().to_vec() }
}

fn origin_from(origin: wire::HandoverOrigin) -> Read<own::HandoverOrigin> {
    if origin.caller == 0 {
        return Err(invalid());
    }
    Ok(own::HandoverOrigin { caller: origin.caller, source: fingerprint(&origin.source)? })
}

pub(super) fn pasted_to(request: u64, result: own::PasteResult) -> wire::CheckedPasted {
    use wire::checked_pasted::Result as Outcome;
    let result = match result {
        own::PasteResult::Complete { bytes_written } => Outcome::Complete(bytes_written),
        own::PasteResult::Refused(reason) => Outcome::Refused(reason as i32),
        own::PasteResult::Incomplete { bytes_written } => Outcome::Incomplete(wire::PasteIncomplete { bytes_written }),
    };
    wire::CheckedPasted { request, result: Some(result) }
}

pub(super) fn pasted_from(pasted: wire::CheckedPasted) -> Read<FromHolder> {
    use wire::checked_pasted::Result as Outcome;
    let result = match required(pasted.result)? {
        Outcome::Complete(bytes_written) => own::PasteResult::Complete { bytes_written: receipt(bytes_written)? },
        Outcome::Refused(reason) => own::PasteResult::Refused(Refusal::from_code(reason)),
        Outcome::Incomplete(partial) => {
            own::PasteResult::Incomplete { bytes_written: partial.bytes_written.map(receipt).transpose()? }
        }
    };
    Ok(FromHolder::CheckedPasted { request: pasted.request, result })
}

fn receipt(written: u32) -> Read<u32> {
    if written > 64 << 10 {
        return Err(invalid());
    }
    Ok(written)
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
