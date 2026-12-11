//! How a build was made, as it says it ([`Made`]), and the one rule by
//! which a build of a release is shown to people ([`Made::shown`]).

/// How a build was made: by the release pipeline or anywhere else, from
/// which commit; or it doesn't say. A build can't say the release pipeline
/// made it without saying its commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Made {
    /// It doesn't say: built before versions carried their commit, outside
    /// a git checkout, or by a daemon whose release doesn't tell it.
    Unsaid,
    /// The release pipeline built it from `commit`: the published build of
    /// its release.
    Released { commit: String },
    /// Built anywhere else from `commit` (`just install`, a branch,
    /// uncommitted work), even of a tagged commit.
    Local { commit: String },
}

impl Made {
    /// A build of `release` made so, as people read it: `0.2.0
    /// (a1b2c3d)`, `0.2.0 (a1b2c3d, local build)`, or `0.1.0` for one that
    /// doesn't say.
    pub fn shown(&self, release: &str) -> String {
        match self {
            Made::Released { commit } => format!("{release} ({commit})"),
            Made::Local { commit } => format!("{release} ({commit}, local build)"),
            Made::Unsaid if release.is_empty() => "an unknown version".into(),
            Made::Unsaid => release.to_string(),
        }
    }

    /// The commit it was built from, if it says.
    pub fn commit(&self) -> Option<&str> {
        match self {
            Made::Released { commit } | Made::Local { commit } => Some(commit),
            Made::Unsaid => None,
        }
    }

    /// The release pipeline built it.
    pub fn released(&self) -> bool {
        matches!(self, Made::Released { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_way_a_build_was_made_is_shown_by_one_rule() {
        let commit = || "a1b2c3d".to_string();
        assert_eq!(Made::Released { commit: commit() }.shown("0.1.3"), "0.1.3 (a1b2c3d)");
        assert_eq!(Made::Local { commit: commit() }.shown("0.1.3"), "0.1.3 (a1b2c3d, local build)");
        assert_eq!(Made::Unsaid.shown("0.1.2"), "0.1.2");
        assert_eq!(Made::Unsaid.shown(""), "an unknown version");
    }
}
