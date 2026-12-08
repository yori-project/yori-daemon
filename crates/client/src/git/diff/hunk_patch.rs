//! Making the patch of one hunk again, to stage or unstage it alone.

use super::{Change, FileDiff, LineKind};

/// A path as a patch must give it to `git apply`: C-quoted when it has a
/// quote, a backslash or a control character, else as is.
pub fn quote(path: &str) -> String {
    if !path.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
        return path.to_string();
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        push_quoted(&mut out, c);
    }
    out.push('"');
    out
}

/// `c` onto a quoted path: escaped when it is a quote, a backslash or a
/// control character (in octal, byte by byte, when it has no letter).
fn push_quoted(out: &mut String, c: char) {
    match c {
        '"' => out.push_str("\\\""),
        '\\' => out.push_str("\\\\"),
        '\n' => out.push_str("\\n"),
        '\t' => out.push_str("\\t"),
        '\r' => out.push_str("\\r"),
        c if c.is_control() => {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("\\{b:03o}"));
            }
        }
        c => out.push(c),
    }
}

/// Which way a hunk's patch is applied to the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// A hunk of the work tree's changes, onto the index (staging it).
    Stage,
    /// A hunk of the index's changes, taken back out of it (unstaging it).
    Unstage,
}

/// The patch of hunk `index` of `file` alone, for `git apply --cached`
/// (forwards to stage it, with `-R` to unstage it): its header as git
/// would write it for that hunk, then the hunk, each line's bytes as git
/// wrote them. A rename's hunk is a change to its new name only, so
/// unstaging one leaves the rename staged.
pub fn hunk_patch(file: &FileDiff, index: usize) -> Option<Vec<u8>> {
    let hunk = file.hunks.get(index)?;
    let (a, b) = (format!("a/{}", file.path), format!("b/{}", file.path));
    let mut out = format!("diff --git {} {}\n", quote(&a), quote(&b));
    match file.change {
        Change::New => {
            out.push_str(&format!("new file mode {}\n", file.mode.as_deref().unwrap_or("100644")));
            out.push_str(&format!("--- /dev/null\n+++ {}\n", quote(&b)));
        }
        Change::Deleted => {
            out.push_str(&format!("deleted file mode {}\n", file.mode.as_deref().unwrap_or("100644")));
            out.push_str(&format!("--- {}\n+++ /dev/null\n", quote(&a)));
        }
        Change::Modified | Change::Renamed | Change::Copied => {
            out.push_str(&format!("--- {}\n+++ {}\n", quote(&a), quote(&b)));
        }
    }
    out.push_str(&hunk.header());
    out.push('\n');
    let mut out = out.into_bytes();
    for line in &hunk.lines {
        out.push(match line.kind {
            LineKind::Context => b' ',
            LineKind::Removed => b'-',
            LineKind::Added => b'+',
        });
        out.extend_from_slice(line.bytes());
        out.push(b'\n');
        if line.no_newline {
            out.extend_from_slice(b"\\ No newline at end of file\n");
        }
    }
    Some(out)
}
