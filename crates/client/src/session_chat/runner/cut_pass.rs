//! Tests only, in a client built with the `test-hooks` feature (as the
//! scenario harness's `yori` is): a client a test started
//! ([`TEST_STARTED_VAR`]) with [`CUT_PASS_VAR`] set has its first pass of
//! the chat to a device it added cut as it begins. A client a person
//! started takes no such setting, and says it ignored it.

use yori_proto::test_started::TEST_STARTED_VAR;

/// Set, a client a test started cuts its connection as its first pass of
/// the chat to a device it added begins.
pub(crate) const CUT_PASS_VAR: &str = "YORI_TEST_CHAT_CUT_PASS";

/// Whether this client cuts its first pass, as its environment asks:
/// said on stderr when asked of a client a person started, which ignores
/// it.
pub(super) fn asked() -> bool {
    let set = |var: &str| std::env::var_os(var).is_some();
    let (asked, test_started) = (set(CUT_PASS_VAR), set(TEST_STARTED_VAR));
    let takes = taken(asked, test_started);
    if asked && !takes {
        eprintln!("yori: {CUT_PASS_VAR} is for clients tests start only: ignored");
    }
    takes
}

/// Whether a client takes the cut `asked` for: only one a test started.
fn taken(asked: bool, test_started: bool) -> bool {
    asked && test_started
}

#[cfg(test)]
mod tests {
    use super::taken;

    #[test]
    fn only_a_client_a_test_started_cuts_its_pass() {
        assert!(taken(true, true));
        assert!(!taken(true, false), "a client a person started cut its pass");
        assert!(!taken(false, true));
    }
}
