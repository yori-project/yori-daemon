//! Safe subset of `.git/config` parsed for isolated host-side Git operations.
//!
//! Preserves repository format, filemode, and line-ending settings so
//! `git status` agrees with the user's checkout while refusing arbitrary repo
//! configuration (`filter.*`, `core.fsmonitor`, `core.sshCommand`, `include.*`).

use crate::provider::SandboxError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitObjectFormat {
    Sha1,
    Sha256,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitAutoCrlf {
    False,
    True,
    Input,
}

impl GitAutoCrlf {
    fn as_str(self) -> &'static str {
        match self {
            Self::False => "false",
            Self::True => "true",
            Self::Input => "input",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitEol {
    Native,
    Lf,
    Crlf,
}

impl GitEol {
    fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Lf => "lf",
            Self::Crlf => "crlf",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SafeGitSettings {
    pub(crate) format: GitObjectFormat,
    pub(crate) filemode: bool,
    pub(crate) autocrlf: GitAutoCrlf,
    pub(crate) eol: GitEol,
}

impl Default for SafeGitSettings {
    fn default() -> Self {
        Self { format: GitObjectFormat::Sha1, filemode: true, autocrlf: GitAutoCrlf::False, eol: GitEol::Native }
    }
}

impl SafeGitSettings {
    pub(crate) fn render_isolated_config(self) -> String {
        let filemode = if self.filemode { "true" } else { "false" };
        let autocrlf = self.autocrlf.as_str();
        let eol = self.eol.as_str();
        let (ver, ext) = match self.format {
            GitObjectFormat::Sha1 => (0, ""),
            GitObjectFormat::Sha256 => (1, "[extensions]\n\tobjectformat = sha256\n"),
        };
        format!(
            "[core]\n\trepositoryformatversion = {ver}\n\tfilemode = {filemode}\n\tautocrlf = {autocrlf}\n\teol = {eol}\n\tbare = false\n\tprecomposeUnicode = true\n\tfsmonitor = false\n\thooksPath = /dev/null\n{ext}"
        )
    }
}

pub(crate) fn parse_safe_git_settings(config_bytes: &[u8]) -> Result<SafeGitSettings, SandboxError> {
    let text = String::from_utf8_lossy(config_bytes);
    let (mut section, mut version, mut settings) = (String::new(), 0u32, SafeGitSettings::default());
    for raw in text.lines() {
        let line = raw.split(['#', ';']).next().unwrap_or("").trim();
        if let Some(sec) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = sec.trim().to_ascii_lowercase();
        } else if let Some((k, v)) = line.split_once('=') {
            apply_git_config_entry(&section, k.trim(), v.trim(), &mut version, &mut settings)?;
        } else if section == "core" {
            apply_bare_core_flag(line, &mut settings);
        }
    }
    if version == 0 {
        settings.format = GitObjectFormat::Sha1;
    }
    Ok(settings)
}

fn apply_bare_core_flag(line: &str, settings: &mut SafeGitSettings) {
    if line.eq_ignore_ascii_case("filemode") {
        settings.filemode = true;
    } else if line.eq_ignore_ascii_case("autocrlf") {
        settings.autocrlf = GitAutoCrlf::True;
    }
}

fn apply_git_config_entry(
    section: &str,
    raw_key: &str,
    raw_val: &str,
    version: &mut u32,
    settings: &mut SafeGitSettings,
) -> Result<(), SandboxError> {
    let key = raw_key.to_ascii_lowercase();
    let val = unquote_git_scalar(raw_val).to_ascii_lowercase();
    if section == "core" {
        apply_core_entry(&key, &val, version, settings)?;
    } else if section == "extensions" {
        settings.format = parse_git_extension(&key, &val)?;
    }
    Ok(())
}

fn apply_core_entry(
    key: &str,
    val: &str,
    version: &mut u32,
    settings: &mut SafeGitSettings,
) -> Result<(), SandboxError> {
    match key {
        "repositoryformatversion" => *version = parse_repo_format_version(val)?,
        "filemode" => settings.filemode = parse_git_bool(val, "core.filemode")?,
        "autocrlf" => settings.autocrlf = parse_git_autocrlf(val)?,
        "eol" => settings.eol = parse_git_eol(val)?,
        _ => {}
    }
    Ok(())
}

fn unquote_git_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return trimmed.to_string() };
    let (mut out, mut chars) = (String::with_capacity(inner.len()), inner.chars());
    while let Some(ch) = chars.next() {
        out.push(if ch == '\\' { chars.next().unwrap_or(ch) } else { ch });
    }
    out
}

fn parse_git_bool(val: &str, key: &str) -> Result<bool, SandboxError> {
    match val {
        "" | "false" | "no" | "off" => Ok(false),
        "true" | "yes" | "on" => Ok(true),
        _ => val.parse::<i64>().map(|n| n != 0).map_err(|_| SandboxError::Config(format!("invalid {key} '{val}'"))),
    }
}

fn parse_git_autocrlf(val: &str) -> Result<GitAutoCrlf, SandboxError> {
    if val == "input" {
        return Ok(GitAutoCrlf::Input);
    }
    Ok(if parse_git_bool(val, "core.autocrlf")? { GitAutoCrlf::True } else { GitAutoCrlf::False })
}

fn parse_git_eol(val: &str) -> Result<GitEol, SandboxError> {
    match val {
        "lf" => Ok(GitEol::Lf),
        "crlf" => Ok(GitEol::Crlf),
        "native" => Ok(GitEol::Native),
        _ => Err(SandboxError::Config(format!("invalid core.eol '{val}'"))),
    }
}

fn parse_repo_format_version(val: &str) -> Result<u32, SandboxError> {
    let version = val.parse::<u32>().map_err(|_| SandboxError::Config("invalid repositoryformatversion".into()))?;
    if version > 1 {
        return Err(SandboxError::Config(format!("unsupported Git repositoryformatversion {version}")));
    }
    Ok(version)
}

fn parse_git_extension(key: &str, val: &str) -> Result<GitObjectFormat, SandboxError> {
    if key == "objectformat" {
        return match val {
            "sha1" => Ok(GitObjectFormat::Sha1),
            "sha256" => Ok(GitObjectFormat::Sha256),
            _ => Err(SandboxError::Config(format!("unsupported Git objectformat '{val}'"))),
        };
    }
    Err(SandboxError::Config(format!(
        "cloning a Git repository with extension '{key}' into sandbox is not supported; mount the folder instead"
    )))
}
