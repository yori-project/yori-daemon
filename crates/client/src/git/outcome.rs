//! How a git menu action's exec ended when git itself had nothing to say: the
//! words every action uses, so the changes view says one thing for one cause
//! whichever row was picked.

use super::changes::reason;
use crate::ExecOutput;
use std::time::Duration;

/// Why an exec that ran past `limit` made nothing.
pub(super) fn timed_out(limit: Duration) -> String {
    format!("git took longer than {} s, and was ended", limit.as_secs())
}

/// Why an exec failed: no git there, no repository any more, else git's
/// own reason.
pub(super) fn failure(out: &ExecOutput) -> String {
    match out.code {
        Some(127) => "git isn't installed there".into(),
        Some(3) => "that folder isn't in a repository any more".into(),
        _ => reason(out, "git failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::scratch::output;

    #[test]
    fn outcome_says_no_git_no_repository_or_git_s_reason() {
        assert_eq!(failure(&output(127, "", "")), "git isn't installed there");
        assert_eq!(
            failure(&output(3, "", "fatal: not a git repository")),
            "that folder isn't in a repository any more"
        );
        assert_eq!(failure(&output(1, "", "hint: x\nfatal: bad object\n")), "fatal: bad object");
        assert_eq!(failure(&output(1, "", "")), "git failed");
        assert_eq!(timed_out(Duration::from_secs(60)), "git took longer than 60 s, and was ended");
    }
}
