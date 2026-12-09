//! Named constants as a golden text file keeps them, for a constant whose
//! bytes only a live connection or a computation shows.

/// `constants` as a golden text file keeps them: `NAME = value`, a line
/// each.
pub fn listed(constants: &[(&str, String)]) -> String {
    constants.iter().map(|(name, value)| format!("{name} = {value}\n")).collect()
}
