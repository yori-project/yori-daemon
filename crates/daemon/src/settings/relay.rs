//! `network.relay`: this machine's **home relay**, the
//! one relay it is reached through while someone who needs it is let in.
//! Yori's hosted relay unless `config.toml` names another (while the
//! hosted relay has no name, a machine left at it
//! has no relay at all, and says so)
//! (`relay = "relay.example.org"`, with `:port` when it isn't 443 and
//! `#sha256:…` for one known by its pin), or `relay = "off"`: this
//! machine is reachable through no relay, whatever its trust store says.
//! Dialing other machines through their relays stays each machine's own
//! toggle.

use yori_net::relay::RelayAddress;
use yori_proto::relay::NoRelay;

/// Yori's hosted relay, the default home relay. Its name isn't chosen
/// yet: until it is, this is a name
/// under the reserved `.invalid` domain, which never resolves, so a
/// machine left at the default reaches no relay when no regional hosted
/// relays are configured.
pub const HOSTED_RELAY: &str = "relay.yori.invalid";

/// Yori's built-in hosted regional relays. The daemon measures latency to
/// each and picks the closest reachable region as its home relay unless
/// `network.relay` is set explicitly in `config.toml`.
pub const HOSTED_RELAYS: &[&str] = &[
    // Tokyo (asia-northeast1)
    "35.213.15.137#sha256:da69a4200afb42faa8867ff36f64f6865e9947c68a54bc8388142a8244d2d37b",
    // London (europe-west2)
    "35.214.93.24#sha256:c6b0277e8c1032163e194763a2fed34c31cb4bfd55354cf971e658c7099bdf32",
];

/// Parse [`HOSTED_RELAYS`] into typed [`RelayAddress`] values.
pub fn hosted_relays() -> Vec<RelayAddress> {
    HOSTED_RELAYS
        .iter()
        .map(|entry| RelayAddress::parse(entry).expect("built-in hosted relay entry must parse"))
        .collect()
}

/// What `network.relay` says for a machine reachable through no relay,
/// in any case.
const OFF: &str = "off";

/// Words that read as a switch and not as a relay's host: refused as
/// unreadable, never taken for a relay of that name.
const SWITCHES: &[&str] = &["on", "true", "yes", "enabled", "none", "false", "no", "disabled"];

/// This machine's home relay, that it uses none, or that what
/// `config.toml` says of it can't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeRelay {
    /// Never at a relay.
    Off,
    /// At this relay, while someone who needs it is let in.
    At(RelayAddress),
    /// Left at Yori's hosted relay, which has no name yet
    /// ([`HOSTED_RELAY`]): no relay until
    /// one is set, and told as that, never as an address nobody
    /// reaches.
    Unnamed,
    /// What `config.toml` says of it can't be read: at no relay, as `Off`,
    /// so a typo never sends a machine to a relay its owner didn't name;
    /// and never told to anyone as using none, so an owner's home keeps
    /// where the machine was reached until it is fixed.
    Unreadable,
}

impl HomeRelay {
    /// Yori's hosted relay, the default: [`HomeRelay::Unnamed`] while it
    /// has no name.
    pub fn hosted() -> HomeRelay {
        HomeRelay::Unnamed
    }

    /// What `network.relay` says, or why it can't be read: `off` in any
    /// case, and never a word that reads as a switch for a relay's host.
    pub fn read(value: &toml::Value) -> Result<HomeRelay, String> {
        let said = "must be a relay (\"relay.example.org\", with \":port\" if it isn't 443) or \"off\"";
        let Some(text) = value.as_str().map(str::trim) else { return Err(said.to_string()) };
        if text.eq_ignore_ascii_case(OFF) {
            return Ok(HomeRelay::Off);
        }
        if SWITCHES.iter().any(|switch| text.eq_ignore_ascii_case(switch)) {
            return Err(format!("{said}: {text:?} reads as a switch, not a relay"));
        }
        let relay = RelayAddress::parse(text).map_err(|why| format!("{said}: {why:#}"))?;
        Ok(HomeRelay::of(relay))
    }

    /// At `relay`, unless it is the hosted relay's placeholder name, which
    /// is no relay.
    fn of(relay: RelayAddress) -> HomeRelay {
        match relay.host.eq_ignore_ascii_case(HOSTED_RELAY) {
            true => HomeRelay::Unnamed,
            false => HomeRelay::At(relay),
        }
    }

    /// What `network.relay` (`at`) says, or [`HomeRelay::Unreadable`]
    /// when it can't be read, saying so in `said`.
    pub(super) fn read_or_unreadable(value: &toml::Value, at: &str, said: &mut Vec<String>) -> HomeRelay {
        HomeRelay::read(value).unwrap_or_else(|why| {
            said.push(super::ignored(at, &why, "no relay"));
            HomeRelay::Unreadable
        })
    }

    /// The relay, unless there is none.
    pub fn address(&self) -> Option<&RelayAddress> {
        match self {
            HomeRelay::Off | HomeRelay::Unnamed | HomeRelay::Unreadable => None,
            HomeRelay::At(relay) => Some(relay),
        }
    }

    /// Why there is none, as it is told: `None` while there is one,
    /// and for one that can't be read, which is told nothing.
    pub fn why_none(&self) -> Option<NoRelay> {
        match self {
            HomeRelay::Off => Some(NoRelay::Off),
            HomeRelay::Unnamed => Some(NoRelay::Unnamed),
            HomeRelay::At(_) | HomeRelay::Unreadable => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<HomeRelay, String> {
        HomeRelay::read(&toml::Value::String(text.to_string()))
    }

    #[test]
    fn the_default_is_the_hosted_relay_which_has_no_name_yet_so_no_relay() {
        assert_eq!(HomeRelay::hosted(), HomeRelay::Unnamed);
        assert!(HOSTED_RELAY.ends_with(".invalid"), "the hosted relay has a name: make it the default");
        // Its placeholder written by hand is no relay either.
        for written in [HOSTED_RELAY, "RELAY.yori.invalid", "relay.yori.invalid:8443"] {
            assert_eq!(read(written), Ok(HomeRelay::Unnamed), "{written}");
        }
        assert_eq!((HomeRelay::Unnamed.address(), HomeRelay::Unnamed.why_none()), (None, Some(NoRelay::Unnamed)));
        assert_eq!(HomeRelay::Off.why_none(), Some(NoRelay::Off));
        assert_eq!(HomeRelay::Unreadable.why_none(), None, "told nothing");
    }

    #[test]
    fn a_relay_is_read_with_its_port_and_pin_and_off_is_none() {
        for off in ["off", " off ", "Off", "OFF"] {
            assert_eq!(read(off), Ok(HomeRelay::Off), "{off:?}");
        }
        assert_eq!(HomeRelay::Off.address(), None);
        assert_eq!(HomeRelay::Unreadable.address(), None);
        let pin = format!("sha256:{}", "ab".repeat(32));
        for written in ["relay.example.org", "relay.example.org:8443", &format!("203.0.113.7:8443#{pin}")] {
            let relay = read(written).unwrap();
            assert_eq!(relay.address().map(ToString::to_string).as_deref(), Some(written));
        }
    }

    #[test]
    fn what_isnt_a_relay_says_how_one_is_written() {
        for bad in ["", "https://relay.example.org", "relay.example.org#sha256:12", "OFF!"] {
            let why = read(bad).unwrap_err();
            assert!(why.starts_with("must be a relay (\"relay.example.org\""), "{bad:?}: {why}");
        }
        assert!(HomeRelay::read(&toml::Value::Boolean(false)).unwrap_err().contains("or \"off\""));
    }

    #[test]
    fn a_word_that_reads_as_a_switch_is_never_a_relay_of_that_name() {
        for switch in ["none", "None", "false", "FALSE", "no", "disabled", "on", "true", "yes", "Enabled"] {
            let why = read(switch).unwrap_err();
            assert!(why.ends_with("reads as a switch, not a relay"), "{switch:?}: {why}");
        }
        assert!(read("relay-on-the-lan").is_ok(), "a host with such a word in it is a host");
    }

    #[test]
    fn built_in_hosted_relays_all_parse_and_have_pins() {
        let relays = hosted_relays();
        assert_eq!(relays.len(), 2);
        assert!(relays.iter().all(|r| r.pin.is_some()));
    }
}
