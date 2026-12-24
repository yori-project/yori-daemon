use super::super::{file_name, interpreter};
use super::image::{FileIdentity, NativeImage, script_path};
use crate::holder::checked_command;
use anyhow::{Context as _, Result, ensure};
use std::{
    ffi::OsStr,
    io::Read as _,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
};
use yori_proto::holder::checked::InstalledCommandCheck;

const SHEBANG_LIMIT: u64 = 256;

pub(crate) struct ExpectedLaunch(NativeImage);

pub(crate) struct ResolvedLaunch {
    pub(crate) expected: ExpectedLaunch,
    pub(crate) exec_argv: Option<Vec<String>>,
}

impl ExpectedLaunch {
    #[cfg(test)]
    pub(crate) fn capture(argv: &[String], command: &InstalledCommandCheck) -> Result<Self> {
        Ok(Self::capture_with_path(argv, command, None)?.expected)
    }

    /// Capture the expected native executable, arguments, and script identity.
    /// When `path_env` is provided, pinned `#!/usr/bin/env <interpreter>` scripts
    /// are resolved strictly against absolute `PATH` entries and returned in
    /// `exec_argv` so the holder spawns the resolved interpreter directly.
    pub(crate) fn capture_with_path(
        argv: &[String],
        command: &InstalledCommandCheck,
        path_env: Option<&OsStr>,
    ) -> Result<ResolvedLaunch> {
        let path = Path::new(argv.first().context("the selected command is empty")?);
        checked_command::recheck(path, command)?;
        let arguments: Vec<Vec<u8>> = argv.iter().map(|argument| argument.as_bytes().to_vec()).collect();
        let executable = FileIdentity::capture(path).context("the selected command is unavailable")?;
        let mut header = Vec::new();
        std::fs::File::open(path)?.take(SHEBANG_LIMIT).read_to_end(&mut header)?;
        let (expected, exec_argv) = if header.starts_with(b"#!") {
            script_launch(path, &arguments, &header, path_env)?
        } else {
            (direct_launch(path, executable, arguments)?, None)
        };
        checked_command::recheck(path, command)?;
        Ok(ResolvedLaunch { expected: Self(expected), exec_argv })
    }

    pub(super) fn verify(&self, observed: &NativeImage) -> Result<()> {
        ensure!(&self.0 == observed, "the destination is not the selected native launch");
        Ok(())
    }
}

fn direct_launch(path: &Path, executable: FileIdentity, arguments: Vec<Vec<u8>>) -> Result<NativeImage> {
    let script = script_path(path.as_os_str().as_bytes(), &arguments)?
        .map(|script| {
            let path = Path::new(OsStr::from_bytes(&script));
            FileIdentity::capture(path).context("the selected script is unavailable")
        })
        .transpose()?;
    Ok(NativeImage { executable, arguments, script })
}

fn script_launch(
    path: &Path,
    arguments: &[Vec<u8>],
    header: &[u8],
    path_env: Option<&OsStr>,
) -> Result<(NativeImage, Option<Vec<String>>)> {
    let end = header.iter().position(|byte| *byte == b'\n').context("the interpreter header is incomplete")?;
    let line = header[2..end].trim_ascii();
    let split = line.iter().position(|byte| byte.is_ascii_whitespace()).unwrap_or(line.len());
    let interpreter = &line[..split];
    let interpreter_path = Path::new(OsStr::from_bytes(interpreter));
    ensure!(interpreter_path.is_absolute(), "the interpreter must be absolute");
    let optional = line[split..].trim_ascii();
    if file_name(interpreter) == b"env"
        && let Some(path_env) = path_env
    {
        return env_script_launch(path, arguments, optional, path_env);
    }
    let executable = FileIdentity::capture(interpreter_path).context("the selected interpreter is unavailable")?;
    let mut expanded = vec![interpreter.to_vec()];
    if !optional.is_empty() {
        expanded.push(optional.to_vec());
    }
    expanded.push(path.as_os_str().as_bytes().to_vec());
    expanded.extend_from_slice(&arguments[1..]);
    ensure!(
        script_path(interpreter, &expanded)?.as_deref() == Some(path.as_os_str().as_bytes()),
        "the interpreter launch cannot be bound"
    );
    let script = FileIdentity::capture(path).context("the selected script is unavailable")?;
    Ok((NativeImage { executable, arguments: expanded, script: Some(script) }, None))
}

fn env_script_launch(
    path: &Path,
    arguments: &[Vec<u8>],
    optional: &[u8],
    path_env: &OsStr,
) -> Result<(NativeImage, Option<Vec<String>>)> {
    let (name, extra_flags) = parse_env_args(optional)?;
    let resolved = resolve_absolute_on_path(name, path_env)?;
    let resolved_bytes = resolved.as_os_str().as_bytes().to_vec();
    let executable = FileIdentity::capture(&resolved).context("the resolved interpreter is unavailable")?;
    let mut expanded = vec![resolved_bytes.clone()];
    expanded.extend(extra_flags.iter().map(|flag| flag.to_vec()));
    expanded.push(path.as_os_str().as_bytes().to_vec());
    expanded.extend_from_slice(&arguments[1..]);
    ensure!(
        script_path(&resolved_bytes, &expanded)?.as_deref() == Some(path.as_os_str().as_bytes()),
        "the interpreter launch cannot be bound"
    );
    let exec_argv = expanded
        .iter()
        .map(|arg| std::str::from_utf8(arg).map(str::to_owned).context("resolved launch argv must be UTF-8"))
        .collect::<Result<Vec<String>>>()?;
    let script = FileIdentity::capture(path).context("the selected script is unavailable")?;
    Ok((NativeImage { executable, arguments: expanded, script: Some(script) }, Some(exec_argv)))
}

fn parse_env_args(optional: &[u8]) -> Result<(&[u8], Vec<&[u8]>)> {
    let tokens: Vec<&[u8]> = optional.split(|byte| byte.is_ascii_whitespace()).filter(|t| !t.is_empty()).collect();
    let (name, flags) = match tokens.as_slice() {
        [name] => (*name, Vec::new()),
        [b"-S", name, flags @ ..] => (*name, flags.to_vec()),
        _ => anyhow::bail!("the env interpreter wrapper cannot be bound"),
    };
    ensure!(
        !name.contains(&b'/') && interpreter::interpreter(name).is_some(),
        "the env target is not a known interpreter"
    );
    Ok((name, flags))
}

/// Resolve an env interpreter strictly on absolute `PATH` entries so a
/// relative entry cannot hijack launch identity from the working directory.
fn resolve_absolute_on_path(name: &[u8], path_env: &OsStr) -> Result<PathBuf> {
    let name = OsStr::from_bytes(name);
    std::env::split_paths(path_env)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
        .context("the env interpreter could not be resolved on absolute PATH")
}

fn is_executable(path: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: NUL-terminated path; access(X_OK) has no memory effects.
    path.is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
}
