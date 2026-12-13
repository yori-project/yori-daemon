//! What a daemon a test started does differently. A test says it started a
//! daemon ([`yori_daemon::TEST_STARTED_VAR`]), and only such a daemon takes the
//! settings for tests: ports the OS picks, where its forwards listen, the
//! harness's LAN, the short timers, a chat relay that holds little and the
//! addresses it tells, each
//! said in its log as for tests only, and holds a test asks for
//! ([`Holds`]). A daemon a person started takes none of them, and says it
//! ignored each one set. A daemon a test started also never asks the real
//! releases' host, so the marker set by accident means no update is
//! offered: its log says that too.

use yori_daemon::{ChatBounds, Config};
use yori_net::nearby::{Lan, TEST_LAN_VAR};
use yori_net::relay::{TEST_ADDRESSES_VAR, tell_found_addresses};
use yori_proto::test_started::FORWARD_ADDRESS_VAR;
use yori_proto::timers;

/// Who started a daemon, as its environment says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartedBy {
    Test,
    Person,
}

/// What the log says of a daemon a test started.
const TEST_STARTED_NOTE: &str = "is set: this daemon takes the settings for tests and asks no releases' host but a \
                                 stand-in, so it offers no update (for tests only)";

impl StartedBy {
    fn from_env() -> StartedBy {
        match std::env::var_os(yori_daemon::TEST_STARTED_VAR) {
            Some(_) => StartedBy::Test,
            None => StartedBy::Person,
        }
    }

    /// What a test asked for under `var`, if this daemon takes it: only
    /// a daemon a test started does. One a person started says it
    /// ignored it.
    fn takes<T>(self, var: &str, asked: Option<T>) -> Option<T> {
        match (self, asked) {
            (StartedBy::Test, asked) => asked,
            (StartedBy::Person, Some(_)) => {
                eprintln!("yori: {var} is for daemons tests start only: ignored");
                None
            }
            (StartedBy::Person, None) => None,
        }
    }
}

/// The first thing `yori daemon` does, before anything reads a timer:
/// the short timers if a test started it and asked for them, the real
/// ones otherwise, whatever its environment says.
pub fn take_timers() {
    let asked = std::env::var(timers::SWITCH_VAR).is_ok_and(|switch| switch == timers::SHORT);
    match StartedBy::from_env().takes(timers::SWITCH_VAR, asked.then_some(())) {
        Some(()) => timers::use_short(),
        None => timers::use_real(),
    }
}

/// What a daemon takes of the settings for tests beyond its `Config`.
#[derive(Clone, Copy)]
pub struct ForTests {
    pub started: StartedBy,
    pub holds: Holds,
}

/// `config` with this process's settings for tests, as far as the daemon
/// takes them; and who started it, and where it holds. Decided before it
/// says it listens, so a person's daemon says then what it ignored.
pub fn take(config: &mut Config) -> ForTests {
    let started = StartedBy::from_env();
    let any_port = std::env::var_os(yori_daemon::ANY_PORT_VAR).map(|_| ());
    config.any_port = started.takes(yori_daemon::ANY_PORT_VAR, any_port).is_some();
    let bounds = std::env::var_os(yori_daemon::CHAT_BOUNDS_VAR).map(|_| ChatBounds::from_env());
    config.chat_bounds = started.takes(yori_daemon::CHAT_BOUNDS_VAR, bounds).unwrap_or(ChatBounds::Real);
    let asked_lan = std::env::var_os(TEST_LAN_VAR).map(|_| Lan::from_env());
    config.lan = lan(started, started.takes(TEST_LAN_VAR, asked_lan));
    if let Some(at) = started.takes(FORWARD_ADDRESS_VAR, std::env::var(FORWARD_ADDRESS_VAR).ok()) {
        config.forward_addresses = vec![forward_address(&at)];
    }
    let listed = std::env::var_os(TEST_ADDRESSES_VAR).map(|_| ());
    if started.takes(TEST_ADDRESSES_VAR, listed).is_none() {
        tell_found_addresses();
    }
    if started == StartedBy::Person {
        config.hosted_relays = yori_daemon::settings::hosted_relays();
    }
    let holds = std::env::var_os(yori_daemon::HOLDS_VAR).map(|_| ());
    ForTests { started, holds: Holds(started.takes(yori_daemon::HOLDS_VAR, holds).is_some()) }
}

/// Said once the daemon listens, beside the other settings for tests it
/// runs on: that a test started it, if one did.
pub fn say(started: StartedBy) {
    if started == StartedBy::Test {
        eprintln!("yori: {} {TEST_STARTED_NOTE}", yori_daemon::TEST_STARTED_VAR);
    }
}

/// Whether a daemon holds where a test asked it to
/// ([`yori_daemon::HOLDS_VAR`]): before it says it listens, and before it
/// restarts in place, each time until a line comes on its stdin, or it
/// ends. A restarted image reads on from the same stdin, so a test lets
/// each hold go with a line of its own.
#[derive(Clone, Copy)]
pub struct Holds(bool);

impl Holds {
    /// Hold here (`place` says where, in the log), if asked.
    pub async fn at(self, place: &str) -> anyhow::Result<()> {
        use anyhow::Context as _;
        if !self.0 {
            return Ok(());
        }
        eprintln!("yori: held {place} until a line on stdin (for tests only)");
        tokio::task::spawn_blocking(read_a_line_of_stdin)
            .await
            .context("holding for a test")?
            .context("reading stdin while holding for a test")
    }
}

/// Read stdin up to and including its next newline, or its end, a byte at
/// a time from its descriptor (`std::io::stdin` buffers): nothing after the
/// line is read, as it is the next image's.
fn read_a_line_of_stdin() -> std::io::Result<()> {
    use std::io::Read as _;
    use std::os::fd::FromRawFd as _;
    // SAFETY: descriptor 0 stays open; `ManuallyDrop` never closes it.
    let stdin = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) });
    let mut byte = [0u8];
    while (&*stdin).read(&mut byte)? == 1 && byte[0] != b'\n' {}
    Ok(())
}

/// The loopback address a test's daemon's forwards listen at alone. One
/// that isn't a loopback address can't be: the daemon refuses to start, as
/// a forward must never listen where another device reaches it.
fn forward_address(at: &str) -> std::net::IpAddr {
    match at.parse::<std::net::IpAddr>() {
        Ok(ip) if ip.is_loopback() => ip,
        _ => panic!("{FORWARD_ADDRESS_VAR}={at:?} isn't a loopback address"),
    }
}

/// Where the daemon announces and looks for machines: the
/// harness's LAN when it was given and taken; else mDNS, but never for a
/// daemon a test started, which must not multicast on a real network.
fn lan(started: StartedBy, taken: Option<anyhow::Result<Lan>>) -> Lan {
    match (taken, started) {
        (Some(Ok(lan)), _) => lan,
        (Some(Err(e)), _) => {
            eprintln!("yori: not looking for machines on the LAN: {e:#}");
            Lan::off()
        }
        (None, StartedBy::Test) => Lan::off(),
        (None, StartedBy::Person) => Lan::mdns(),
    }
}

#[cfg(test)]
mod tests {
    use super::{StartedBy, lan};
    use yori_net::nearby::Lan;

    #[test]
    fn a_setting_for_tests_is_taken_only_by_a_daemon_a_test_started() {
        assert_eq!(StartedBy::Test.takes("YORI_TEST_X", Some(3)), Some(3));
        assert_eq!(StartedBy::Test.takes::<u8>("YORI_TEST_X", None), None);
        assert_eq!(StartedBy::Person.takes("YORI_TEST_X", Some(3)), None);
        assert_eq!(StartedBy::Person.takes::<u8>("YORI_TEST_X", None), None);
    }

    #[test]
    fn the_harnesss_lan_is_taken_only_by_a_daemon_a_test_started() {
        let harness = || Lan::test("127.0.0.1:40123".parse().unwrap()).unwrap();
        assert!(lan(StartedBy::Test, Some(Ok(harness()))).is_test());
        let person = lan(StartedBy::Person, StartedBy::Person.takes("YORI_TEST_LAN", Some(Ok(harness()))));
        assert!(!person.is_test() && !person.is_off(), "mDNS, as for every user");
        assert!(lan(StartedBy::Test, None).is_off(), "a test's daemon never multicasts");
        assert!(lan(StartedBy::Test, Some(Err(anyhow::anyhow!("not an address")))).is_off());
    }
}
