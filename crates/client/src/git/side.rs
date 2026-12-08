//! One side of a changed file, read whole: a blob of the
//! repository, or the work tree's file, for the changes view to highlight
//! as the file it is. One exec on the repository's machine, as every read
//! here; a side over 1 MiB is never sent, only said to be too big.

use super::READ_TIMEOUT;
use super::changes::{PRELUDE, Side, reason, sh};
use crate::{Client, Error, Exec, ExecOutput};
use std::path::Path;

/// The most a side may be to be read, in bytes: what an exec's output holds.
pub const SIDE_MAX: usize = 1 << 20;

/// The exit code of a side's exec that says it is over [`SIDE_MAX`].
const TOO_BIG: u32 = 5;

/// A side's exec: its size first, so one too big costs no more than
/// saying so (`$((n))`: some `wc` pad their count). A link in the work
/// tree is where it points, as git keeps it, never the file there.
const SIDE: &str = r#"case $2 in
blob) n=$(g cat-file -s "$3") || exit 4;;
file) if [ -L "$3" ]; then n=0; else n=$(wc -c < "$3") || exit 4; fi;;
*) exit 0;;
esac
[ "$((n))" -le "$4" ] || exit 5
case $2 in
blob) g cat-file blob "$3";;
file) if [ -L "$3" ]; then readlink -n -- "$3"; else cat < "$3"; fi;;
esac"#;

/// A side as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideText {
    /// Its whole text (bytes that aren't UTF-8 as U+FFFD, as a diff's lines are).
    Whole(String),
    /// It is over [`SIDE_MAX`]: not read.
    TooBig,
}

/// The exec that reads `side` of a file in the repository at `root`.
pub fn side_exec(root: &Path, side: &Side) -> Exec {
    let (kind, name) = match side {
        Side::Blob(id) => ("blob", id.as_str()),
        Side::File(path) => ("file", path.as_str()),
        Side::None => ("none", ""),
    };
    let args = vec![root.display().to_string(), kind.into(), name.into(), SIDE_MAX.to_string()];
    sh(format!("{PRELUDE}{SIDE}"), args, None, READ_TIMEOUT)
}

/// What a side's exec read. A side that grew past [`SIDE_MAX`] while it
/// was read is too big as well.
pub fn parse_side(out: &ExecOutput) -> Result<SideText, String> {
    match out.code {
        Some(TOO_BIG) => Ok(SideText::TooBig),
        Some(0) if out.stdout_cut => Ok(SideText::TooBig),
        Some(0) => Ok(SideText::Whole(String::from_utf8_lossy(&out.stdout).into_owned())),
        _ => Err(reason(out, "couldn't read the file")),
    }
}

impl Client {
    /// One side of a changed file in the repository at `root`, whole, for
    /// the changes view's highlighting: at most 1 MiB, a
    /// bigger one said to be. An Owner of the machine only.
    pub async fn git_side(&self, root: &Path, side: &Side) -> Result<SideText, Error> {
        let out = self.exec(side_exec(root, side)).await?;
        parse_side(&out).map_err(Error::Refused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    fn out(code: u32, stdout: &[u8], stdout_cut: bool) -> ExecOutput {
        ExecOutput {
            code: Some(code),
            signal: None,
            timed_out: false,
            stdout: Bytes::copy_from_slice(stdout),
            stderr: Bytes::from_static(b"fatal: Not a valid object name 12ab\n"),
            stdout_cut,
            stderr_cut: false,
        }
    }

    #[test]
    fn a_side_is_asked_for_by_what_it_is_and_the_most_it_may_be() {
        let blob = side_exec(Path::new("/r"), &Side::Blob("12ab".into()));
        assert_eq!(blob.argv[4..], ["/r", "blob", "12ab", "1048576"].map(String::from));
        let file = side_exec(Path::new("/r"), &Side::File("src/a b.rs".into()));
        assert_eq!(file.argv[4..], ["/r", "file", "src/a b.rs", "1048576"].map(String::from));
        assert_eq!(file.timeout, Some(READ_TIMEOUT));
    }

    #[test]
    fn a_side_is_its_whole_text_or_too_big_or_gits_reason() {
        assert_eq!(parse_side(&out(0, b"fn main() {}\n", false)), Ok(SideText::Whole("fn main() {}\n".into())));
        assert_eq!(parse_side(&out(0, b"caf\xe9\n", false)), Ok(SideText::Whole("caf\u{fffd}\n".into())));
        assert_eq!(parse_side(&out(TOO_BIG, b"", false)), Ok(SideText::TooBig));
        assert_eq!(parse_side(&out(0, b"grew meanwhile", true)), Ok(SideText::TooBig), "cut: it grew as it was read");
        assert_eq!(parse_side(&out(4, b"", false)), Err("fatal: Not a valid object name 12ab".into()));
    }
}
