use super::Refusal;
use std::fmt;

const MAX_PATH: usize = 4096;
const MAX_ARGUMENTS: usize = 64;
const MAX_COMMAND: usize = 16 << 10;
/// Maximum UTF-8 bytes in one explicitly reviewed brief.
pub const MAX_BRIEF: usize = 64 << 10;

/// Exact source IDs and a bounded absolute UTF-8 folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceAddress {
    session: u64,
    terminal: u64,
    folder: String,
}

impl SourceAddress {
    /// Validate IDs and folder without interpreting shell syntax.
    pub fn new(session: u64, terminal: u64, folder: String) -> Result<Self, Refusal> {
        if session == 0 || terminal == 0 || !absolute_path(&folder) {
            return Err(Refusal::InvalidRequest);
        }
        Ok(Self { session, terminal, folder })
    }

    /// Exact session ID, not a display name.
    pub fn session(&self) -> u64 {
        self.session
    }

    /// Exact terminal ID, not a display name.
    pub fn terminal(&self) -> u64 {
        self.terminal
    }

    /// The folder the user reviewed.
    pub fn folder(&self) -> &str {
        &self.folder
    }
}

/// An installed absolute executable with literal, bounded arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    executable: String,
    arguments: Vec<String>,
}

impl Command {
    /// Validate the catalog's underlying argv, without its login wrapper.
    pub fn new(executable: String, arguments: Vec<String>) -> Result<Self, Refusal> {
        if !absolute_path(&executable) || arguments.len() > MAX_ARGUMENTS {
            return Err(Refusal::InvalidRequest);
        }
        if arguments.iter().any(|arg| arg.len() > MAX_PATH || arg.contains('\0')) {
            return Err(Refusal::InvalidRequest);
        }
        if executable.len() + arguments.iter().map(String::len).sum::<usize>() > MAX_COMMAND {
            return Err(Refusal::InvalidRequest);
        }
        Ok(Self { executable, arguments })
    }

    /// Exact installed absolute path.
    pub fn executable(&self) -> &str {
        &self.executable
    }

    /// Literal arguments; none are evaluated by a shell.
    pub fn arguments(&self) -> &[String] {
        &self.arguments
    }

    /// Underlying direct-spawn argv.
    pub fn argv(&self) -> Vec<String> {
        std::iter::once(self.executable.clone()).chain(self.arguments.iter().cloned()).collect()
    }
}

/// Validated brief text kept only for this delivery; diagnostics redact it.
#[derive(Clone, PartialEq, Eq)]
pub struct ReviewedBrief(String);

impl ReviewedBrief {
    /// Preserve UTF-8 exactly; reject controls except LF/TAB and oversized text.
    pub fn new(text: String) -> Result<Self, Refusal> {
        if text.is_empty() || text.len() > MAX_BRIEF {
            return Err(Refusal::InvalidRequest);
        }
        if text.chars().any(|character| character.is_control() && !matches!(character, '\n' | '\t')) {
            return Err(Refusal::InvalidRequest);
        }
        Ok(Self(text))
    }

    /// Exact reviewed bytes, only for the checked input writer.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ReviewedBrief {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ReviewedBrief([redacted])")
    }
}

fn absolute_path(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_PATH && !path.contains('\0')
}
