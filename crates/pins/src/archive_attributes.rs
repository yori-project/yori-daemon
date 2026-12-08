//! The `.gitattributes` settings that make GitHub's archive of a commit
//! differ from the commit's own objects. A pinned tree must have none, or every
//! build from the archive would be refused.

/// Attributes that change an archive whenever set, with or without a value.
const REFUSED_WHEN_SET: [&str; 5] = ["export-ignore", "export-subst", "ident", "filter", "working-tree-encoding"];

/// Refuse a tree whose `.gitattributes` files, given as (path, bytes), set
/// any attribute that changes an archive. Every line counts, macro
/// definitions too, which is stricter than git but never looser.
pub fn refuse_archive_attributes(files: &[(String, Vec<u8>)]) -> Result<(), String> {
    for (path, bytes) in files {
        for (number, line) in String::from_utf8_lossy(bytes).lines().enumerate() {
            if let Some(token) = attributes(line).into_iter().find(|token| changes_archives(token)) {
                return Err(format!(
                    "{path} sets {token} (line {}), which changes what GitHub's archive of the commit holds",
                    number + 1
                ));
            }
        }
    }
    Ok(())
}

/// The attribute tokens of one line: everything after its pattern (or a
/// macro's `[attr]name`), a quoted pattern taken whole.
fn attributes(line: &str) -> Vec<&str> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Vec::new();
    }
    let rest = match line.strip_prefix('"') {
        Some(quoted) => quoted_pattern_rest(quoted),
        None => line.split_once(char::is_whitespace).map_or("", |(_, rest)| rest),
    };
    rest.split_whitespace().collect()
}

/// What follows a quoted pattern's closing quote (`\"` doesn't close it).
fn quoted_pattern_rest(quoted: &str) -> &str {
    let mut escaped = false;
    for (index, c) in quoted.char_indices() {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => return &quoted[index + 1..],
            _ => escaped = false,
        }
    }
    ""
}

/// Whether `token` sets an attribute that changes archives: `-name` unsets
/// it and `!name` leaves it unspecified, so neither does.
fn changes_archives(token: &str) -> bool {
    if token.starts_with('-') || token.starts_with('!') {
        return false;
    }
    let (name, value) = token.split_once('=').map_or((token, None), |(name, value)| (name, Some(value)));
    REFUSED_WHEN_SET.contains(&name) || (name == "eol" && value == Some("crlf"))
}

#[cfg(test)]
mod tests;
