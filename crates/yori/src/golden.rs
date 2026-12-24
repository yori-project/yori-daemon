//! What 0.1.1's `yori` prints or writes that another release reads, held
//! to golden output (`golden/0.1.1/`): `yori connect` reads another
//! machine's `yori`, the app reads this machine's, and a daemon of one
//! release reads files `yori` of another wrote. Each is captured from the
//! code that says it, never from a running daemon; with
//! `YORI_GOLDEN=write` the tests write the golden files instead. The
//! captures beside their code (`trust`'s, `restart`'s, `service_start`'s
//! and `connect::events`'s tests) use [`folder`] too.

use clap::CommandFactory as _;
use yori_golden::{GoldenFolder, samples};
use yori_proto::SessionInfo;

/// The golden output of the 0.1.1 release.
pub(crate) fn folder() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.1"))
}

/// Lines as a golden text file keeps them, each ending in a newline.
pub(crate) fn text(lines: impl IntoIterator<Item = String>) -> Vec<u8> {
    lines.into_iter().map(|line| line + "\n").collect::<String>().into_bytes()
}

/// `yori --version`, which `yori connect` compares across machines, for a
/// release, a local build and a build that knows no commit.
#[test]
fn release_prints_its_version() {
    let stamps = ["0.1.1+a1b2c3d", "0.1.1+a1b2c3d.local", "0.1.1"];
    let shown = stamps.map(|stamp| {
        // Clap keeps a version for the life of the program, as `yori` does.
        let shown: &'static str = Box::leak(yori_version::Version::parse(stamp).shown().into_boxed_str());
        crate::cli::Cli::command().version(shown).render_version().to_string()
    });
    folder().check("cli/version.txt", shown.concat().as_bytes());
}

/// `yori ls`, for each sample list of sessions, a blank line between them:
/// as 0.1.1 printed them of a daemon that keeps what each person has
/// seen, its golden file's first half. Its second, of a daemon that keeps
/// none, is of a release older than 0.1.1, which this release doesn't list.
/// A kept terminal's line no longer says what it comes back as: that may be
/// its agent's conversation now, not only a shell. Nothing reads those words.
#[test]
fn release_prints_its_sessions() {
    let lists: Vec<Vec<SessionInfo>> = samples();
    let mut lines = Vec::new();
    for list in &lists {
        lines.extend(crate::ls::listing(list));
        lines.push(String::new());
    }
    let made = text(lines);
    let printed = String::from_utf8(folder().read("cli/ls.txt")).unwrap();
    let printed = printed.replace("lost (kept): comes back as a shell when", "lost (kept): comes back when");
    assert!(printed.as_bytes().starts_with(&made), "yori ls prints otherwise than 0.1.1 did");
}
