//! A machine this home dials, as its daemon keeps it: its name, key,
//! addresses, relay and SSH address, what it gives this home, and when
//! it was last reached.

use super::{Fingerprint, Role, SessionId};
use std::fmt;
use yori_proto::relay::NoRelay;

/// A machine this home dials: reached with
/// [`crate::Client::connect_to`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// Its name here: a label, unique among the machines this home dials.
    pub name: String,
    /// Its device key's fingerprint: what tells it apart, never its name.
    pub fingerprint: Fingerprint,
    /// Where it is dialed, in order.
    pub addresses: Vec<String>,
    /// What it gives this home there.
    pub gives: Gives,
    /// How this home reaches it over SSH to open its folders in an editor:
    /// recorded by `yori connect`, or set by hand ([`crate::Client::set_ssh`],
    /// `yori machines ssh`); `None` until then.
    pub ssh: Option<SshAddress>,
    /// When a client of this home last reached it (said hello there), as
    /// this home's daemon keeps it across restarts: how long ago by the
    /// daemon's clock, counted from when this client was told by its own, so no
    /// two clocks are compared. `None` if none has, or from a daemon without
    /// [`Feature::MachineSeen`](crate::Feature::MachineSeen). [`seen_words`] says it.
    pub last_seen: Option<std::time::SystemTime>,
    /// Who let this home in there, as this home's daemon keeps
    /// it: what a session's chat joins by itself from.
    pub let_in: Vec<crate::Letter>,
    /// Its home relay, and whether this home dials it there, or why it
    /// has none, as this home's daemon keeps what it told; `None` while it has
    /// told nothing (a Yori from before relays, or never reached since), or
    /// from a daemon before relays.
    pub relay: Option<Result<MachineRelay, NoRelay>>,
    /// True when this machine is a sandbox VM supervised by the host daemon.
    pub is_sandbox: bool,
}

/// A machine's home relay, as the home that dials it keeps it
/// ([`Machine::relay`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineRelay {
    /// Where it is, as a person reads it (`relay.example.org`, never its
    /// pin).
    pub shown: String,
    /// This home dials the machine through it, as well as at its
    /// addresses ([`crate::Client::set_relay`]).
    pub on: bool,
    /// This home has no address of the machine's own: only its relay
    /// reaches it, so it stays on (turning it off is refused).
    pub relay_only: bool,
}

/// When a machine was last reached, as a machine row says it after
/// "offline · ": "seen just
/// now" under a minute, then whole minutes, hours and days ("seen 3 min
/// ago", "seen 5 h ago", "seen 1 day ago", "seen 2 days ago"), so a row
/// says something new at most once a minute ([`seen_changes`]). The app
/// and `yori machines` both say it so.
pub fn seen_words(age: std::time::Duration) -> String {
    let age = age.as_secs();
    match age {
        0..60 => "seen just now".into(),
        60..3600 => format!("seen {} min ago", age / 60),
        3600..86_400 => format!("seen {} h ago", age / 3600),
        86_400..172_800 => "seen 1 day ago".into(),
        _ => format!("seen {} days ago", age / 86_400),
    }
}

/// How long after being `age` old [`seen_words`] next says something else:
/// at the next whole minute under an hour, hour under a day, then day.
pub fn seen_changes(age: std::time::Duration) -> std::time::Duration {
    let age = age.as_secs();
    let step = if age < 3600 {
        60
    } else if age < 86_400 {
        3600
    } else {
        86_400
    };
    std::time::Duration::from_secs((age / step + 1) * step - age)
}

/// An SSH address: where ssh goes, as a person typed it
/// (`alice@build`, or a `Host` name of the ssh config), and the port only
/// when one was given.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SshAddress {
    /// `user@host`, or a host of the ssh config.
    pub address: String,
    /// The port, when one was given (ssh's config decides it otherwise).
    pub port: Option<u16>,
}

/// The longest SSH address kept, in bytes.
pub const MAX_SSH_ADDRESS: usize = yori_proto::MAX_SSH_ADDRESS;

impl SshAddress {
    /// Why it can't be an SSH address, if it can't: empty, past 255 bytes,
    /// with whitespace or a control character, starting with `-`, or port
    /// 0. The daemon checks the same, and decides.
    pub fn problem(&self) -> Option<String> {
        yori_proto::ssh_problem(&yori_proto::SshAddress { address: self.address.clone(), port: self.port })
    }
}

impl fmt::Display for SshAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.port {
            Some(port) => write!(f, "{}, port {port}", self.address),
            None => f.write_str(&self.address),
        }
    }
}

/// What another machine gives this home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gives {
    /// Owner of that machine.
    Owner,
    /// A role in each of these sessions there.
    Sessions(Vec<GivenSession>),
}

/// A role another machine gives this home in one of its sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GivenSession {
    /// The session, by its id there.
    pub session: SessionId,
    /// Its name, as that machine last said.
    pub name: Option<String>,
    /// The role there.
    pub role: Role,
}

/// This home as other machines know it: [`crate::Client::key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThisMachine {
    /// What it calls itself.
    pub name: String,
    /// Its device key's fingerprint.
    pub fingerprint: Fingerprint,
}

#[cfg(test)]
mod seen_tests {
    use super::{seen_changes, seen_words};
    use std::time::Duration;

    #[test]
    fn when_a_machine_was_last_reached_is_said_in_whole_minutes_hours_and_days() {
        let said = |secs| seen_words(Duration::from_secs(secs));
        assert_eq!(said(0), "seen just now");
        assert_eq!(said(59), "seen just now");
        assert_eq!(said(60), "seen 1 min ago");
        assert_eq!(said(200), "seen 3 min ago");
        assert_eq!(said(3599), "seen 59 min ago");
        assert_eq!(said(3600), "seen 1 h ago");
        assert_eq!(said(5 * 3600 + 59), "seen 5 h ago");
        assert_eq!(said(86_399), "seen 23 h ago");
        assert_eq!(said(86_400), "seen 1 day ago");
        assert_eq!(said(172_799), "seen 1 day ago");
        assert_eq!(said(172_800), "seen 2 days ago");
        assert_eq!(said(45 * 86_400), "seen 45 days ago");
    }

    #[test]
    fn the_words_change_at_most_once_a_minute_and_only_when_they_do() {
        let next = |secs| seen_changes(Duration::from_secs(secs)).as_secs();
        // Within the first hour, at the next whole minute.
        assert_eq!(next(0), 60);
        assert_eq!(next(59), 1);
        assert_eq!(next(200), 40);
        // Then at the next hour, then the next day.
        assert_eq!(next(3600), 3600);
        assert_eq!(next(5 * 3600 + 10), 3590);
        assert_eq!(next(86_400), 86_400);
        assert_eq!(next(172_800 + 7), 86_393);
        // And what they say then is new; just before, it isn't.
        for age in [0, 59, 200, 3599, 3600, 7_000, 86_399, 86_400, 200_000] {
            let step = seen_changes(Duration::from_secs(age)).as_secs();
            assert!(step >= 1);
            assert_eq!(seen_words(Duration::from_secs(age + step - 1)), seen_words(Duration::from_secs(age)), "{age}");
            assert_ne!(seen_words(Duration::from_secs(age + step)), seen_words(Duration::from_secs(age)), "{age}");
        }
    }
}
