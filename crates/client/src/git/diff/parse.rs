//! Reading git's patches: every file of one, its names, hunks and lines,
//! a bad line skipped, never a panic.

use super::{Change, FileDiff, Hunk, Line, LineKind};
use std::borrow::Cow;
use std::iter::Peekable;

/// A path as git prints it in a patch: C-quoted (`"t\tab.txt"`) when it has
/// unusual characters, else as is.
pub(super) fn unquote(text: &str) -> String {
    let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) else { return text.to_string() };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut chars = inner.bytes().peekable();
    while let Some(b) = chars.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        bytes.push(unescape(&mut chars));
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The byte a backslash and what `chars` holds after it stand for; a
/// backslash at the end is itself.
fn unescape(chars: &mut Peekable<impl Iterator<Item = u8>>) -> u8 {
    match chars.next() {
        Some(b'n') => b'\n',
        Some(b't') => b'\t',
        Some(b'r') => b'\r',
        Some(b'a') => 7,
        Some(b'b') => 8,
        Some(b'f') => 12,
        Some(b'v') => 11,
        Some(d @ b'0'..=b'7') => octal(d, chars),
        Some(other) => other,
        None => b'\\',
    }
}

/// An octal escape starting with digit `first`: up to two more digits
/// from `chars`, the value cut to a byte.
fn octal(first: u8, chars: &mut Peekable<impl Iterator<Item = u8>>) -> u8 {
    let mut v = u32::from(first - b'0');
    for _ in 0..2 {
        match chars.peek() {
            Some(n @ b'0'..=b'7') => {
                v = v * 8 + u32::from(n - b'0');
                chars.next();
            }
            _ => break,
        }
    }
    (v & 0xff) as u8
}

/// The path of a `--- a/x` or `+++ b/x` line (`None` for `/dev/null`).
fn side_path(rest: &str) -> Option<String> {
    // Git ends the name with a tab when it has a space.
    let rest = rest.strip_suffix('\t').unwrap_or(rest);
    if rest == "/dev/null" {
        return None;
    }
    let name = unquote(rest);
    Some(name.strip_prefix("a/").or_else(|| name.strip_prefix("b/")).map(str::to_string).unwrap_or(name))
}

/// `-38,9` or `+38` as `(38, 9)` or `(38, 1)`.
fn range(text: &str) -> Option<(u32, u32)> {
    let text = &text[1..];
    match text.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// `@@ -38,9 +38,24 @@ impl SessionStore`.
fn hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ ")?;
    let (ranges, section) = rest.split_once(" @@").unwrap_or((rest, ""));
    let mut parts = ranges.split(' ');
    let (old_start, old_len) = range(parts.next().filter(|p| p.starts_with('-'))?)?;
    let (new_start, new_len) = range(parts.next().filter(|p| p.starts_with('+'))?)?;
    Some(Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        section: section.strip_prefix(' ').unwrap_or(section).to_string(),
        lines: Vec::new(),
    })
}

/// Every file in `patch`, git's patch as it wrote it, in its order. A file
/// whose header is cut off is left out; one whose last hunk is cut keeps
/// what came.
pub fn parse(patch: impl AsRef<[u8]>) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut in_hunk = false;
    // Lines still owed to the current hunk, old side and new side: a line
    // past them is a header line again, whatever it starts with.
    let mut owed = (0u32, 0u32);
    for bytes in patch.as_ref().split(|b| *b == b'\n') {
        let line = String::from_utf8_lossy(bytes);
        let line = line.as_ref();
        if let Some(rest) = line.strip_prefix("diff --git ") {
            files.push(file_named(rest));
            in_hunk = false;
            continue;
        }
        let Some(file) = files.last_mut() else { continue };
        if in_hunk && (owed.0 > 0 || owed.1 > 0) {
            in_hunk = hunk_line(file, bytes, &mut owed);
            continue;
        }
        if in_hunk && line.starts_with('\\') {
            mark_no_newline(file);
            continue;
        }
        if let Some(h) = hunk_header(line) {
            owed = (h.old_len, h.new_len);
            file.hunks.push(h);
            in_hunk = true;
            continue;
        }
        in_hunk = false;
        header_line(file, line);
    }
    settle_names(&mut files);
    files
}

/// A file as its `diff --git a/x b/x` line names it (`rest`, after `diff
/// --git `): the paths, taken whole when both are the same.
fn file_named(rest: &str) -> FileDiff {
    let (a, b) = git_header_names(rest);
    let mut file = FileDiff {
        path: b.clone().unwrap_or_default(),
        from: None,
        change: Change::Modified,
        old_id: None,
        new_id: None,
        mode: None,
        binary: false,
        hunks: Vec::new(),
        whole: true,
    };
    if let (Some(a), Some(b)) = (a, b)
        && a != b
    {
        file.from = Some(a);
    }
    file
}

/// One line of `file`'s last hunk, `owed` counted down; whether the hunk
/// goes on (a line no hunk has ends it).
fn hunk_line(file: &mut FileDiff, bytes: &[u8], owed: &mut (u32, u32)) -> bool {
    let Some(hunk) = file.hunks.last_mut() else { return true };
    let (kind, text) = match bytes.first() {
        Some(b' ') => (LineKind::Context, &bytes[1..]),
        Some(b'-') => (LineKind::Removed, &bytes[1..]),
        Some(b'+') => (LineKind::Added, &bytes[1..]),
        // An empty context line (some tools trim its space).
        None => (LineKind::Context, &b""[..]),
        Some(b'\\') => {
            if let Some(l) = hunk.lines.last_mut() {
                l.no_newline = true;
            }
            return true;
        }
        _ => return false,
    };
    *owed = owed_after(*owed, kind);
    hunk.lines.push(line_of(kind, text));
    true
}

/// The lines still owed to a hunk, old side and new side, after one of `kind`.
fn owed_after((old, new): (u32, u32), kind: LineKind) -> (u32, u32) {
    match kind {
        LineKind::Context => (old.saturating_sub(1), new.saturating_sub(1)),
        LineKind::Removed => (old.saturating_sub(1), new),
        LineKind::Added => (old, new.saturating_sub(1)),
    }
}

/// A hunk's line of `kind`, its `text` as git wrote it: shown with U+FFFD
/// for what isn't UTF-8, its bytes kept then.
fn line_of(kind: LineKind, text: &[u8]) -> Line {
    let (shown, raw) = match String::from_utf8_lossy(text) {
        Cow::Borrowed(t) => (t.to_string(), None),
        Cow::Owned(t) => (t, Some(text.to_vec())),
    };
    Line { kind, text: shown, no_newline: false, raw }
}

/// Git said "\ No newline at end of file" after `file`'s last line.
fn mark_no_newline(file: &mut FileDiff) {
    if let Some(l) = file.hunks.last_mut().and_then(|h| h.lines.last_mut()) {
        l.no_newline = true;
    }
}

/// What one kind of header line says of its file, from what follows how
/// the line starts.
type ReadHeader = fn(&mut FileDiff, &str);

/// What each header line git writes before a file's hunks says of it, by
/// how the line starts: the first that fits.
const HEADERS: &[(&str, ReadHeader)] = &[
    ("--- ", old_side),
    ("+++ ", new_side),
    ("rename from ", |file, p| {
        file.from = Some(unquote(p));
        file.change = Change::Renamed;
    }),
    ("rename to ", |file, p| {
        file.path = unquote(p);
        file.change = Change::Renamed;
    }),
    ("copy from ", |file, p| {
        file.from = Some(unquote(p));
        file.change = Change::Copied;
    }),
    ("copy to ", |file, p| {
        file.path = unquote(p);
        file.change = Change::Copied;
    }),
    ("new file mode ", |file, m| {
        file.change = Change::New;
        file.mode = Some(m.to_string());
    }),
    ("deleted file mode ", |file, m| {
        file.change = Change::Deleted;
        file.mode = Some(m.to_string());
    }),
    ("new mode ", |file, m| file.mode = Some(m.to_string())),
    ("index ", index),
];

/// A header line of `file`'s, before its hunks; a line none of them is
/// says nothing.
fn header_line(file: &mut FileDiff, line: &str) {
    match HEADERS.iter().find_map(|(start, read)| Some((line.strip_prefix(start)?, read))) {
        Some((rest, read)) => read(file, rest),
        None if line.starts_with("Binary files ") || line == "GIT binary patch" => file.binary = true,
        None => {}
    }
}

/// `--- a/x`: a file that had none is new.
fn old_side(file: &mut FileDiff, rest: &str) {
    if side_path(rest).is_none() {
        file.change = Change::New;
    }
}

/// `+++ b/x`: its path, or deleted when it has none.
fn new_side(file: &mut FileDiff, rest: &str) {
    match side_path(rest) {
        Some(p) => file.path = p,
        None => file.change = Change::Deleted,
    }
}

/// `index <old>..<new> [<mode>]`: its blobs, and its mode unless a line
/// before said it.
fn index(file: &mut FileDiff, rest: &str) {
    let (ids, mode) = rest.split_once(' ').unwrap_or((rest, ""));
    if let Some((a, b)) = ids.split_once("..") {
        file.old_id = Some(a.to_string());
        file.new_id = Some(b.to_string());
    }
    if !mode.is_empty() && file.mode.is_none() {
        file.mode = Some(mode.to_string());
    }
}

/// A new or deleted file has no other side; a plain change none either,
/// and takes its old name when it has no new one. A file with no name
/// is left out.
fn settle_names(files: &mut Vec<FileDiff>) {
    for f in files.iter_mut() {
        if matches!(f.change, Change::New | Change::Deleted | Change::Modified) {
            f.from = None;
        }
        if f.change == Change::Modified && f.path.is_empty() {
            f.path = f.from.clone().unwrap_or_default();
        }
    }
    files.retain(|f| !f.path.is_empty());
}

/// The two names of a `diff --git a/x b/y` line. With spaces in them the
/// split is ambiguous; it is taken where both halves name the same file
/// (the usual case), else at the last ` b/`. The `---`, `+++` and rename
/// lines that follow say the names exactly when they differ.
fn git_header_names(rest: &str) -> (Option<String>, Option<String>) {
    if rest.starts_with('"') {
        return quoted_names(rest);
    }
    let a = rest.strip_prefix("a/").unwrap_or(rest);
    if let Some(name) = same_halves(a) {
        return (Some(name.to_string()), Some(name.to_string()));
    }
    match a.rfind(" b/") {
        Some(i) => (Some(a[..i].to_string()), Some(unquote(&a[i + 3..]))),
        None => (None, None),
    }
}

/// Quoted names: the first ends at its closing quote.
fn quoted_names(rest: &str) -> (Option<String>, Option<String>) {
    let mut escaped = false;
    for (i, c) in rest.char_indices().skip(1) {
        match c {
            '\\' if !escaped => escaped = true,
            '"' if !escaped => {
                let a = unquote(&rest[..=i]);
                let b = unquote(rest[i + 1..].trim_start());
                let strip = |s: String, p: &str| s.strip_prefix(p).map(str::to_string).unwrap_or(s);
                return (Some(strip(a, "a/")), Some(strip(b, "b/")));
            }
            _ => escaped = false,
        }
    }
    (None, None)
}

/// The name both halves of `x y b/x y` (after `a/`) are, when they are
/// the same.
fn same_halves(a: &str) -> Option<&str> {
    if a.len() < 3 || !(a.len() - 3).is_multiple_of(2) {
        return None;
    }
    let half = (a.len() - 3) / 2;
    if !(a.is_char_boundary(half) && a.is_char_boundary(half + 3) && &a[half..half + 3] == " b/") {
        return None;
    }
    let (x, y) = (&a[..half], &a[half + 3..]);
    (x == y).then_some(x)
}
