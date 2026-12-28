mod process;
mod records;
#[cfg(test)]
mod tests;

use crate::holder::checked_folder::CheckedFolder;
use crate::platform::limits::BeforeExec;
use anyhow::Result;
use process::Channel;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::{ffi::OsString, path::Path, process::Stdio, sync::atomic::AtomicBool, time::Duration};

const CAPTURE_WAIT: Duration = Duration::from_secs(5);
/// How long an interactive shell is given: people's start-up files take
/// seconds, more so just after a machine started. Only setting up waits for it.
const INTERACTIVE_CAPTURE_WAIT: Duration = Duration::from_secs(15);
/// Given the channel's path. A program that needs no start-up file's `PATH`.
const CAPTURE_COMMAND: &str = r#"exec >"$1"; /usr/bin/env -0 && printf '\000'"#;
/// For a shell that start-up files put in the first one's place (`exec zsh`),
/// which drops the command that one was given and reads its input: ask it
/// again, interactive as the person's terminals have it. No shell's quoting
/// changes this line: it has no backslash but before a double quote.
const ASK_ITS_REPLACEMENT: &str = r#"/bin/sh -c 'shell=$(ps -o comm= -p $PPID); exec "${shell#-}" -i -c "/bin/sh -c \"exec >$1; /usr/bin/env -0 && head -c 1 /dev/zero\""' sh"#;
pub(crate) type Environment = Vec<(OsString, OsString)>;

pub(super) struct CheckedEnvironment<'a> {
    pub(super) shell: &'a Path,
    pub(super) path: &'a Path,
    pub(super) home: Option<&'a Path>,
    pub(super) before: BeforeExec,
    pub(super) cancelled: &'a AtomicBool,
}

pub(super) fn prepare(
    program: &super::Program,
    environment: Environment,
    request: CheckedEnvironment<'_>,
) -> Result<Environment> {
    let Some(checks) = program.checks.as_ref() else { return Ok(environment) };
    let folder = super::checked::prepare(program.argv.as_deref(), request.path, checks, request.home)?;
    let preserved: Environment =
        environment.iter().filter(|(name, _)| name.as_bytes().starts_with(b"YORI_")).cloned().collect();
    let settings = Capture {
        shell: request.shell,
        folder: &folder,
        path: request.path,
        before: request.before,
        cancelled: request.cancelled,
    };
    let captured = capture(environment, settings)?;
    let (captured, _) = super::environment_from(captured, program.env.clone());
    let overrides = preserved.into_iter().chain([(OsString::from("PWD"), request.path.as_os_str().to_owned())]);
    let mut environment = super::merge_environment(captured, overrides);
    environment.retain(|(name, _)| name != crate::shell_integration::REQUIRE_FOLDER);
    let _ = crate::shell_integration::apply_shell_env(&mut environment, request.shell, false);
    Ok(environment)
}

/// The person's environment as an interactive login shell has it: what they
/// export for their terminals in files only such a shell reads, too.
pub(crate) fn interactive_login_environment(cancelled: &AtomicBool) -> Result<Environment> {
    let (environment, shell) = super::environment(Vec::new());
    interactive_capture(environment, &shell, cancelled)
}

fn interactive_capture(environment: Environment, shell: &Path, cancelled: &AtomicBool) -> Result<Environment> {
    let channel = Channel::open()?;
    let (program, mut arguments) = super::login_command(shell, &capture_command(&channel));
    arguments.insert(1, "-i".into());
    let (input, mut asks_again) = std::io::pipe()?;
    writeln!(asks_again, "{ASK_ITS_REPLACEMENT} {}", channel.path())?;
    drop(asks_again);
    let mut command = crate::platform::command::new(program);
    command.args(arguments).env_clear().envs(environment).stdin(input);
    process::run(channel, command, cancelled, BeforeExec::default(), INTERACTIVE_CAPTURE_WAIT)
}

fn capture_command(channel: &Channel) -> [String; 5] {
    ["/bin/sh", "-c", CAPTURE_COMMAND, "sh", &channel.path()].map(str::to_owned)
}

pub(super) struct Capture<'a> {
    pub(super) shell: &'a Path,
    pub(super) folder: &'a CheckedFolder,
    pub(super) path: &'a Path,
    pub(super) before: BeforeExec,
    pub(super) cancelled: &'a AtomicBool,
}

pub(super) fn capture(environment: Environment, settings: Capture<'_>) -> Result<Environment> {
    let channel = Channel::open()?;
    let (shell, arguments) = super::login_command(settings.shell, &capture_command(&channel));
    let mut command = crate::platform::command::new(shell);
    command.args(arguments).env_clear().envs(environment).current_dir(settings.path).stdin(Stdio::null());
    settings.folder.configure(&mut command, settings.path)?;
    process::run(channel, command, settings.cancelled, settings.before, CAPTURE_WAIT)
}
