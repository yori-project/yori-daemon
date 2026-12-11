//! The version every build of Yori says: the release
//! version, the commit it was built from, and whether the release pipeline
//! built it.
//!
//! Each program stamps its own: its build script calls [`stamp`] (this
//! crate is its build-dependency), and its code reads what was stamped
//! with [`stamped!`]. So `yori` says its own package's version and
//! commit, and the app its own, wherever this crate comes from. The stamp
//! moves with every commit, so only the programs are rebuilt for it,
//! nothing under them (the daemon, the protocol, the network). The daemon
//! is told its version by the binary that starts it
//! (`yori_daemon::version::set`).

mod made;
mod stamp;

pub use made::Made;
pub use stamp::stamp;

/// The version the calling package's build script stamped ([`stamp`]),
/// which it says everywhere: the release version, then `+` and the commit
/// it was built from, then `.local` unless the release pipeline built it
/// (`0.2.0+a1b2c3d`, `0.2.0+a1b2c3d.local`). A `&'static str`.
#[macro_export]
macro_rules! stamped {
    // The variable `stamp` sets.
    () => {
        env!("YORI_VERSION")
    };
}

/// A version as builds say it ([`stamped!`]), read apart. Builds from
/// before versions carried their commit say only the release version
/// (`0.1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version<'a> {
    /// The release version, `0.2.0`.
    pub release: &'a str,
    /// The commit it was built from, if it says.
    pub commit: Option<&'a str>,
    /// Built by the release pipeline: the published build of `release`.
    /// A local build, even of the tagged commit, is never one.
    pub released: bool,
}

impl<'a> Version<'a> {
    pub fn parse(v: &'a str) -> Version<'a> {
        let (release, meta) = v.split_once('+').unwrap_or((v, ""));
        let (commit, local) = match meta.strip_suffix(".local") {
            Some(c) => (c, true),
            None => (meta, false),
        };
        let commit = (!commit.is_empty() && commit != "unknown").then_some(commit);
        Version { release, commit, released: commit.is_some() && !local }
    }

    /// How it was made: the commit it says and whether the release
    /// pipeline built it.
    pub fn made(&self) -> Made {
        match (self.commit, self.released) {
            (Some(commit), true) => Made::Released { commit: commit.into() },
            (Some(commit), false) => Made::Local { commit: commit.into() },
            (None, _) => Made::Unsaid,
        }
    }

    /// As people read it ([`Made::shown`]): `0.2.0 (a1b2c3d)`, `0.2.0
    /// (a1b2c3d, local build)`, or `0.1.0` for an older build that doesn't
    /// say.
    pub fn shown(&self) -> String {
        self.made().shown(self.release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_apart() {
        let v = Version::parse("0.2.0+a1b2c3d");
        assert_eq!(v, Version { release: "0.2.0", commit: Some("a1b2c3d"), released: true });
        assert_eq!(v.shown(), "0.2.0 (a1b2c3d)");
        let v = Version::parse("0.2.0+a1b2c3d.local");
        assert_eq!(v, Version { release: "0.2.0", commit: Some("a1b2c3d"), released: false });
        assert_eq!(v.shown(), "0.2.0 (a1b2c3d, local build)");
        let v = Version::parse("0.1.0");
        assert_eq!(v, Version { release: "0.1.0", commit: None, released: false });
        assert_eq!(v.shown(), "0.1.0");
        assert_eq!(Version::parse("0.2.0+unknown.local").shown(), "0.2.0");
        assert_eq!(Version::parse("0.2.0+a1b2c3d").made(), Made::Released { commit: "a1b2c3d".into() });
        assert_eq!(Version::parse("0.2.0+a1b2c3d.local").made(), Made::Local { commit: "a1b2c3d".into() });
        assert_eq!(Version::parse("0.2.0+unknown.local").made(), Made::Unsaid);
    }
}
