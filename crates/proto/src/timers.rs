//! Every product timer a test could wait out, in one table, with the two
//! values each has: the real one every user's `yori`, daemon, holder and
//! app run on, and a short one for tests.
//!
//! **One switch.** [`SWITCH_VAR`] (`YORI_TEST_TIMERS=short`) in a
//! process's environment makes it run on [`Table::SHORT`]; anything else,
//! or nothing, is [`Table::REAL`], exactly the values the timers had
//! before there was a table. It is for tests only, like
//! `YORI_TEST_ANY_PORT`, and is never in `config.toml`. The scenario
//! harness, the app's smoke checks and the tests that start `yori`, a
//! daemon or the app set it; a test whose daemon, holders or client run
//! in its own process calls [`use_short`] first, which sets this
//! process's table without touching the environment (no race with
//! another thread reading it). A process on the short table passes the
//! switch on to the `yori` processes it starts ([`pass_on`]): its holders,
//! a daemon a client starts.
//!
//! **What a test reads.** A test about a timer reads it from [`get`]
//! (never a copied number), so it asserts the same thing on either table:
//! the timer fires, and what follows.
//!
//! **How short.** Each short value is short enough that a test waiting it
//! out costs about a second, and long enough that a loaded machine (load
//! around 15 on the 12-CPU dev server, under `just check`, `just
//! scenarios` and both smoke backends at once) never trips it falsely:
//! the reason is beside each value. Where two timers have to keep an order
//! (a keepalive well under the silence that counts as not answering, under
//! the idle timeout), the short values keep it, and
//! `the_short_table_keeps_every_order_the_real_one_has` checks it.
//!
//! Timers no test waits out are left where they are: a frame's pacing,
//! polls of a few milliseconds, how long a mark shows in the app, and
//! limits of minutes or hours that no test reaches (a pairing window's
//! five minutes, an upload left idle for a minute).

mod real;
mod short;
mod table;

use std::sync::OnceLock;

pub use table::Table;

/// The switch: `short` runs this process on [`Table::SHORT`]. Set only by
/// tests and the scenario harness.
pub const SWITCH_VAR: &str = "YORI_TEST_TIMERS";

/// The value of [`SWITCH_VAR`] that turns the short timers on.
pub const SHORT: &str = "short";

static TABLE: OnceLock<&'static Table> = OnceLock::new();

/// This process's timers: [`Table::SHORT`] when [`SWITCH_VAR`] said
/// `short` at the first look (or [`use_short`] came first), else
/// [`Table::REAL`]. Read once; the same for the life of the process.
pub fn get() -> &'static Table {
    TABLE.get_or_init(|| match std::env::var(SWITCH_VAR) {
        Ok(v) if v == SHORT => &Table::SHORT,
        _ => &Table::REAL,
    })
}

/// Tests only: run this process on the short timers, as if
/// `YORI_TEST_TIMERS=short` were in its environment. Call it before
/// anything reads a timer (a test's daemon, client or harness does it
/// first); once this process has run on the real ones it can't change,
/// and this panics, saying so.
pub fn use_short() {
    let table = TABLE.get_or_init(|| &Table::SHORT);
    assert!(
        table.is_short(),
        "this process already runs on the real timers: call yori_proto::timers::use_short() before anything reads one"
    );
}

/// A daemon a person started: the real timers, whatever its environment
/// says (only a daemon a test started takes [`SWITCH_VAR`]). Call it
/// before anything reads a timer; a process already on the short ones
/// panics, saying so.
pub fn use_real() {
    let table = TABLE.get_or_init(|| &Table::REAL);
    assert!(
        !table.is_short(),
        "this process already runs on the short timers: call yori_proto::timers::use_real() before anything reads one"
    );
}

/// Tests only: [`use_short`], and the variable that puts a process this
/// test starts (`yori`, its daemon, the app) on the same timers.
pub fn short_env() -> (&'static str, &'static str) {
    use_short();
    (SWITCH_VAR, SHORT)
}

/// The variable to give a `yori` process this process starts (a holder, a
/// daemon), so it runs on the same timers: `Some` only on the short ones.
pub fn pass_on() -> Option<(&'static str, &'static str)> {
    get().is_short().then_some((SWITCH_VAR, SHORT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_switch_a_process_runs_on_the_real_timers() {
        // The test runner never sets the switch for this crate's tests.
        if std::env::var_os(SWITCH_VAR).is_none() {
            assert_eq!(*get(), Table::REAL);
            assert_eq!(pass_on(), None);
        }
    }
}
