mod process;
mod records;
#[cfg(test)]
mod tests;

use crate::holder::checked_folder::CheckedFolder;
use crate::platform::limits::BeforeExec;
use anyhow::Result;
use std::os::unix::ffi::OsStrExt as _;
use std::{ffi::OsString, path::Path, sync::atomic::AtomicBool, time::Duration};

const CAPTURE_WAIT: Duration = Duration::from_secs(5);
const CAPTURE_COMMAND: &str = "/usr/bin/env -0 >&3 && printf '\\000' >&3";
type Environment = Vec<(OsString, OsString)>;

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

pub(super) struct Capture<'a> {
    pub(super) shell: &'a Path,
    pub(super) folder: &'a CheckedFolder,
    pub(super) path: &'a Path,
    pub(super) before: BeforeExec,
    pub(super) cancelled: &'a AtomicBool,
}

pub(super) fn capture(environment: Environment, settings: Capture<'_>) -> Result<Environment> {
    let arguments = ["/bin/sh", "-c", CAPTURE_COMMAND].map(str::to_owned);
    let (shell, arguments) = super::login_command(settings.shell, &arguments);
    let mut command = crate::platform::command::new(shell);
    command.args(arguments).env_clear().envs(environment).current_dir(settings.path);
    settings.folder.configure(&mut command, settings.path)?;
    process::run(command, settings.cancelled, settings.before, CAPTURE_WAIT)
}
