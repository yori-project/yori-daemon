//! The daemon's settings: `YORI_HOME/config.toml`, read once when it starts. An
//! unknown key, a value of the wrong kind or one out of range is ignored,
//! saying so in the log and in `yori net` (what is used instead), so a typo
//! never stops the daemon: every terminal would be unreachable until it was
//! fixed. No file means every default.
//!
//! ```toml
//! name = "studio"            # what this machine calls itself (its host name)
//! keep_by_default = false    # new terminals are kept unless asked not to be
//! check_for_updates = true   # false: never asks the releases' host by itself
//!
//! [network]
//! listen = true              # false, or a list of addresses: ["100.64.0.2"]
//! port = 4710                # the UDP port, the same on every machine
//! announce = true            # say so on the LAN while listening
//! lan = true                 # false: never on the LAN at all (no announcing, no looking)
//! idle_timeout = 30          # seconds without a packet before a connection ends
//! keepalive = 5              # seconds between keepalives while one is open
//! relay = "relay.example.org" # this machine's home relay, or "off" ([`relay`])
//! ```

pub(crate) mod edit;
mod relay;

pub use relay::{HOSTED_RELAY, HOSTED_RELAYS, HomeRelay, hosted_relays};

use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

/// The settings file in a home.
pub const SETTINGS_FILE: &str = "config.toml";

/// The most of `config.toml` read.
pub const MAX_SETTINGS_FILE: u64 = 64 << 10;

/// The UDP port every machine listens on unless told otherwise (whether IANA
/// has it registered is still to be checked).
pub const DEFAULT_PORT: u16 = 4710;

/// The idle timeout's default: 30 s (`idle_timeout` in
/// [`yori_proto::timers`]).
pub fn idle_timeout() -> Duration {
    yori_proto::timers::get().idle_timeout
}

/// The idle timeout's range (3 s at
/// the least, so a scenario can use it).
const IDLE_RANGE: (u64, u64) = (3, 300);

/// The keepalive's default: 5 s (`keepalive` in
/// [`yori_proto::timers`]).
pub fn keepalive() -> Duration {
    yori_proto::timers::get().keepalive
}

/// The keepalive's range.
const KEEPALIVE_RANGE: (u64, u64) = (1, 60);

/// What the daemon runs with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// What this machine calls itself, if `config.toml` says (its host
    /// name otherwise).
    pub name: Option<String>,
    /// A terminal started without saying is kept.
    pub keep_by_default: bool,
    /// It looks for new releases by itself. `false`: it
    /// never contacts the releases' host unless asked to update. One that
    /// can't be read is the default, on.
    pub check_for_updates: bool,
    pub network: Network,
}

/// `[network]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub listen: Listen,
    pub port: u16,
    pub announce: bool,
    /// Anything on the LAN at all: `false` means nothing is announced and
    /// nothing looked for, whatever `announce` says (every test's daemon).
    pub lan: bool,
    pub idle_timeout: Duration,
    pub keepalive: Duration,
    /// [`HomeRelay::Unreadable`] when what `config.toml` says of it can't
    /// be read: at no relay, and never told as none.
    pub relay: HomeRelay,
}

/// Where the daemon may listen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listen {
    /// Wherever it can, once there is someone to let in.
    Anywhere,
    /// Never.
    Nowhere,
    /// Only on these addresses.
    On(Vec<IpAddr>),
    /// Never, because what `config.toml` says of it couldn't be read, and
    /// why (fail closed): a typo never opens
    /// a port its owner meant to keep shut.
    Unreadable(String),
}

/// What is said, and used, when `listen` can't be read.
const LISTEN_OFF: &str = "nothing is listened on until it is fixed";

impl Settings {
    /// Every default, but networking off: `config.toml` was there and
    /// couldn't be read, so whether it may listen isn't known.
    fn unreadable(why: String) -> (Settings, Vec<String>) {
        let mut s = Settings::default();
        s.network.listen = Listen::Unreadable(why.clone());
        // Nor anything on the LAN, nor at a relay (fail closed).
        s.network.lan = false;
        s.network.relay = HomeRelay::Unreadable;
        (s, vec![format!("{why}: every other default is used, nothing is on the LAN, and {LISTEN_OFF}")])
    }
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            name: None,
            keep_by_default: false,
            check_for_updates: true,
            network: Network {
                listen: Listen::Anywhere,
                port: DEFAULT_PORT,
                announce: true,
                lan: true,
                idle_timeout: idle_timeout(),
                keepalive: keepalive(),
                relay: HomeRelay::hosted(),
            },
        }
    }
}

impl Settings {
    /// `home`'s settings, and what in them was ignored (each line says what
    /// is used instead).
    pub fn load(home: &Path) -> (Settings, Vec<String>) {
        let path = home.join(SETTINGS_FILE);
        match yori_net::fs::read_capped_following(&path, MAX_SETTINGS_FILE) {
            yori_net::fs::Read::Missing => (Settings::default(), Vec::new()),
            yori_net::fs::Read::Unreadable(why) => {
                Settings::unreadable(format!("{SETTINGS_FILE} can't be read ({why})"))
            }
            yori_net::fs::Read::Bytes(bytes) => match String::from_utf8(bytes) {
                Ok(text) => Settings::parse(&text),
                Err(_) => Settings::unreadable(format!("{SETTINGS_FILE} isn't text")),
            },
        }
    }

    /// Settings from `config.toml`'s text, and what was ignored.
    pub fn parse(text: &str) -> (Settings, Vec<String>) {
        let mut s = Settings::default();
        let mut said = Vec::new();
        let table: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(e) => {
                let why = e.to_string().lines().next().unwrap_or_default().trim().to_string();
                return Settings::unreadable(format!("{SETTINGS_FILE} isn't TOML ({why})"));
            }
        };
        for (key, value) in &table {
            match key.as_str() {
                "name" => match value.as_str().and_then(yori_net::name::usable_name) {
                    Some(name) => s.name = Some(name),
                    None => said.push(ignored("name", "must be a name", "the host name")),
                },
                "keep_by_default" => match value.as_bool() {
                    Some(keep) => s.keep_by_default = keep,
                    None => said.push(ignored("keep_by_default", "must be true or false", "false")),
                },
                "check_for_updates" => match value.as_bool() {
                    Some(check) => s.check_for_updates = check,
                    None => said.push(ignored("check_for_updates", "must be true or false", "true")),
                },
                "network" => match value.as_table() {
                    Some(network) => s.network = Network::parse(network, &mut said),
                    None => {
                        let why = format!("{SETTINGS_FILE}: network must be a table ([network])");
                        s.network.listen = Listen::Unreadable(why.clone());
                        s.network.lan = false;
                        s.network.relay = HomeRelay::Unreadable;
                        said.push(format!(
                            "{why}; every other default is used, nothing is on the LAN, and {LISTEN_OFF}"
                        ));
                    }
                },
                other => said.push(format!("{SETTINGS_FILE}: `{other}` isn't a setting; ignored")),
            }
        }
        (s, said)
    }
}

impl Network {
    fn parse(table: &toml::Table, said: &mut Vec<String>) -> Network {
        let mut n = Settings::default().network;
        for (key, value) in table {
            let at = format!("network.{key}");
            match key.as_str() {
                "listen" => match listen(value) {
                    Some(l) => n.listen = l,
                    None => {
                        let why = format!("{SETTINGS_FILE}: {at} must be true, false or a list of IP addresses");
                        n.listen = Listen::Unreadable(why.clone());
                        said.push(format!("{why}; {LISTEN_OFF}"));
                    }
                },
                "port" => match value.as_integer().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0) {
                    Some(port) => n.port = port,
                    None => said.push(ignored(&at, "must be a port from 1 to 65535", &DEFAULT_PORT.to_string())),
                },
                "announce" => match value.as_bool() {
                    Some(a) => n.announce = a,
                    None => said.push(ignored(&at, "must be true or false", "true")),
                },
                // Read off as off: a typo never turns the LAN on.
                "lan" => match value.as_bool() {
                    Some(l) => n.lan = l,
                    None => {
                        n.lan = false;
                        said.push(ignored(&at, "must be true or false", "false (it couldn't be read)"));
                    }
                },
                "idle_timeout" => match seconds(value, IDLE_RANGE) {
                    Some(t) => n.idle_timeout = t,
                    None => said.push(ignored(&at, &range(IDLE_RANGE), &secs(idle_timeout()))),
                },
                "keepalive" => match seconds(value, KEEPALIVE_RANGE) {
                    Some(t) => n.keepalive = t,
                    None => said.push(ignored(&at, &range(KEEPALIVE_RANGE), &secs(keepalive()))),
                },
                "relay" => n.relay = HomeRelay::read_or_unreadable(value, &at, said),
                other => said.push(format!("{SETTINGS_FILE}: `network.{other}` isn't a setting; ignored")),
            }
        }
        // A keepalive no shorter than the idle timeout would let an idle
        // connection end: half the timeout instead.
        if n.keepalive >= n.idle_timeout {
            let half = Duration::from_secs((n.idle_timeout.as_secs() / 2).max(1));
            said.push(format!(
                "{SETTINGS_FILE}: network.keepalive ({}) must be shorter than network.idle_timeout ({}); {} is used",
                secs(n.keepalive),
                secs(n.idle_timeout),
                secs(half)
            ));
            n.keepalive = half;
        }
        n
    }
}

fn listen(value: &toml::Value) -> Option<Listen> {
    if let Some(b) = value.as_bool() {
        return Some(if b { Listen::Anywhere } else { Listen::Nowhere });
    }
    let list = value.as_array()?;
    let addresses: Option<Vec<IpAddr>> = list.iter().map(|a| a.as_str()?.trim().parse().ok()).collect();
    match addresses? {
        none if none.is_empty() => Some(Listen::Nowhere),
        some => Some(Listen::On(some)),
    }
}

fn seconds(value: &toml::Value, (low, high): (u64, u64)) -> Option<Duration> {
    let n = u64::try_from(value.as_integer()?).ok()?;
    (low..=high).contains(&n).then(|| Duration::from_secs(n))
}

fn range((low, high): (u64, u64)) -> String {
    format!("must be a whole number of seconds from {low} to {high}")
}

fn secs(d: Duration) -> String {
    format!("{} s", d.as_secs())
}

fn ignored(key: &str, rule: &str, used: &str) -> String {
    format!("{SETTINGS_FILE}: {key} {rule}; {used} is used")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_file_and_an_empty_one_are_every_default() {
        let home = std::env::temp_dir().join(format!("yori-settings-none-{}", std::process::id()));
        assert_eq!(Settings::load(&home), (Settings::default(), vec![]));
        assert_eq!(Settings::parse(""), (Settings::default(), vec![]));
        let d = Settings::default();
        assert_eq!((d.network.port, d.network.idle_timeout, d.network.keepalive), (4710, idle_timeout(), keepalive()));
        assert!(!d.keep_by_default && d.network.announce && d.network.listen == Listen::Anywhere);
    }

    #[test]
    fn each_setting_is_read() {
        let (s, said) = Settings::parse(
            r#"
            name = "studio"
            keep_by_default = true
            [network]
            listen = ["127.0.0.1", "::1"]
            port = 4711
            announce = false
            lan = false
            idle_timeout = 3
            keepalive = 1
            relay = "relay.example.org:8443"
            "#,
        );
        assert_eq!(said, Vec::<String>::new());
        assert_eq!(s.network.relay.address().map(ToString::to_string).as_deref(), Some("relay.example.org:8443"));
        assert_eq!(Settings::default().network.relay, HomeRelay::hosted());
        let (unread, said) = Settings::parse("[network]\nrelay = \"https://relay.example.org\"");
        assert_eq!(unread.network.relay, HomeRelay::Unreadable, "unreadable is no relay, never told as off");
        assert_eq!(unread.network.relay.address(), None);
        assert!(said[0].ends_with("; no relay is used"), "{said:?}");
        assert!(!s.network.lan);
        assert!(Settings::default().network.lan);
        assert!(!Settings::parse("[network]\nlan = \"no\"").0.network.lan, "unreadable is off");
        // A `network` that isn't a table, or a file that can't be read at
        // all: the LAN off with listening (fail closed).
        assert!(!Settings::parse("network = 5").0.network.lan);
        assert!(!Settings::unreadable("x".into()).0.network.lan);
        assert!(!Settings::parse("not toml [").0.network.lan);
        for text in ["network = 5", "not toml ["] {
            assert_eq!(Settings::parse(text).0.network.relay, HomeRelay::Unreadable, "{text}");
        }
        // Checking for new releases: on unless it says not, and on, the
        // default, when what it says, or the file, can't be read.
        assert!(Settings::default().check_for_updates && s.check_for_updates);
        assert!(!Settings::parse("check_for_updates = false").0.check_for_updates);
        let (unread, said) = Settings::parse("check_for_updates = \"no\"");
        assert!(unread.check_for_updates, "unreadable is the default");
        assert_eq!(said, ["config.toml: check_for_updates must be true or false; true is used"]);
        assert!(Settings::parse("not toml [").0.check_for_updates);
        assert_eq!(s.name.as_deref(), Some("studio"));
        assert!(s.keep_by_default);
        let n = s.network;
        assert_eq!(n.listen, Listen::On(vec!["127.0.0.1".parse().unwrap(), "::1".parse().unwrap()]));
        assert_eq!((n.port, n.announce), (4711, false));
        assert_eq!((n.idle_timeout, n.keepalive), (Duration::from_secs(3), Duration::from_secs(1)));
        assert_eq!(Settings::parse("[network]\nlisten = false").0.network.listen, Listen::Nowhere);
        assert_eq!(Settings::parse("[network]\nlisten = []").0.network.listen, Listen::Nowhere);
    }

    #[test]
    fn an_unknown_key_or_a_value_out_of_range_is_ignored_saying_what_is_used() {
        let (s, said) = Settings::parse(
            r#"
            colour = "blue"
            name = 7
            [network]
            port = 70000
            idle_timeout = 2
            keepalive = "5"
            listen = ["not an address"]
            annonce = true
            "#,
        );
        let listen = format!("{SETTINGS_FILE}: network.listen must be true, false or a list of IP addresses");
        assert_eq!(s.network.listen, Listen::Unreadable(listen), "fail closed");
        assert_eq!(Settings { network: Network { listen: Listen::Anywhere, ..s.network }, ..s }, Settings::default());
        let all = said.join("\n");
        for expected in [
            "config.toml: `colour` isn't a setting; ignored",
            "config.toml: name must be a name; the host name is used",
            "config.toml: network.port must be a port from 1 to 65535; 4710 is used",
            "config.toml: network.idle_timeout must be a whole number of seconds from 3 to 300; 30 s is used",
            "config.toml: network.keepalive must be a whole number of seconds from 1 to 60; 5 s is used",
            "config.toml: network.listen must be true, false or a list of IP addresses; nothing is listened on until \
             it is fixed",
            "config.toml: `network.annonce` isn't a setting; ignored",
        ] {
            assert!(all.contains(expected), "{expected:?} not in:\n{all}");
        }
        assert_eq!(said.len(), 7, "{all}");
    }

    #[test]
    fn a_keepalive_as_long_as_the_timeout_is_halved_and_bad_toml_is_every_default() {
        let (s, said) = Settings::parse("[network]\nidle_timeout = 10\nkeepalive = 10");
        assert_eq!(s.network.keepalive, Duration::from_secs(5));
        assert!(said[0].contains("must be shorter than network.idle_timeout (10 s); 5 s is used"), "{said:?}");
        let (s, said) = Settings::parse("name = ");
        assert!(matches!(&s.network.listen, Listen::Unreadable(why) if why.starts_with("config.toml isn't TOML (")));
        assert!(said[0].starts_with("config.toml isn't TOML ("), "{said:?}");
        assert!(said[0].ends_with("nothing is listened on until it is fixed"), "{said:?}");
        let (s, _) = Settings::parse("network = 1");
        assert!(matches!(s.network.listen, Listen::Unreadable(_)), "fail closed");
    }
}
