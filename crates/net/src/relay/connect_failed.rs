//! Why a machine got no proved connection to a relay, told apart where the
//! transports are and carried as this value to whatever shows it, which goes by
//! the case and never reads the words (D27). The words say only what is true of
//! each case: where the machine can't tell two causes apart, it names both.

use yori_relay_protocol::majors::Majors;

/// A connection to the relay at `relay` that wasn't made, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectFailed {
    /// The relay, as the machine was given it.
    pub relay: String,
    pub why: Why,
}

/// What became of a connection to a relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The relay's name has no address: it is written wrong, or this
    /// machine can't look names up now.
    Unresolved(Words),
    /// Nothing answered over UDP and no TCP connection was made: the
    /// network lets neither out, or no relay is there. Yori never goes
    /// through a web proxy, so a network that lets traffic out only
    /// through one is such a network.
    Blocked { udp: Words, tcp: Words },
    /// Nothing answered over UDP, and something took the TCP connection
    /// (the relay, or a box on the path to it) and then said nothing in
    /// time.
    Stalled { udp: Words },
    /// Nothing answered over UDP, and over TCP the certificate shown
    /// isn't the one the machine was given: something on the network
    /// reads encrypted traffic, or the relay's pin or certificate isn't
    /// the one given.
    NotItsCertificate { udp: Words, certificate: Words },
    /// The relay's certificate is outside the dates it is good for: it
    /// expired (or isn't good yet), or this machine's clock is wrong.
    Expired(Words),
    /// Over TCP the relay's certificate checked, and it didn't take a
    /// proof bound to the machine's TLS: something on the way ended that
    /// TLS and reads what passes.
    Intercepted,
    /// The relay turned the connection away at one of its limits: it has
    /// as many connections as it takes, as many unproved (that haven't
    /// proved a key yet) as it takes (from everyone, or from this machine's
    /// address or a range of addresses it is in), or it remembers as many ranges of
    /// addresses as it may. (One turned away because its own rate had no
    /// room isn't told over TCP at all.)
    Busy,
    /// The relay turned the connection away because new connections from
    /// this machine's address, or a range of addresses it is in, come
    /// faster than it takes them.
    TooFast,
    /// The relay turned the connection away because it is nearly full,
    /// and this machine's address, or a range of addresses it is in,
    /// already holds its fair share of it.
    NearlyFull,
    /// This device's key has as many connections at the relay as it
    /// allows.
    KeyAtLimit,
    /// This machine's address, or a range of addresses it is in, has as
    /// many connections at the relay as it allows: every machine behind it
    /// counts.
    AddressAtLimit,
    /// Over UDP, the relay didn't take this machine's proof of its key.
    ProofRefused,
    /// The relay refused this machine's proof of its key for a reason this
    /// build doesn't know: one a newer relay gives.
    ProofRefusedUnknown,
    /// The relay and this machine speak no protocol major in common: the
    /// majors the relay said it speaks, which name the side to update.
    NoMajorInCommon(Majors),
    /// The relay wasn't reached, and what each transport said: something
    /// answered over UDP, or TCP failed in a way that names its cause.
    Unreachable { udp: Words, tcp: Words },
    /// The relay, or the machine's own setup, broke the protocol.
    Failed(Words),
}

/// What a transport, or the machine's own setup, said of a failure: words
/// for a person, shown within the failure's own and never read by code,
/// which goes by the case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words(String);

impl Words {
    pub fn new(words: impl Into<String>) -> Words {
        Words(words.into())
    }
}

impl std::fmt::Display for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Display for ConnectFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let relay = self.relay.as_str();
        match &self.why {
            Why::Unresolved(why) => not_reached(f, relay, NotReached::Unresolved(why)),
            Why::Blocked { udp, tcp } => not_reached(f, relay, NotReached::Blocked { udp, tcp }),
            Why::Stalled { udp } => not_reached(f, relay, NotReached::Stalled { udp }),
            Why::Unreachable { udp, tcp } => not_reached(f, relay, NotReached::Unreachable { udp, tcp }),
            Why::NotItsCertificate { udp, certificate } => {
                not_the_relays_tls(f, relay, Untrusted::NotItsCertificate { udp, certificate })
            }
            Why::Expired(why) => not_the_relays_tls(f, relay, Untrusted::Expired(why)),
            Why::Intercepted => not_the_relays_tls(f, relay, Untrusted::Intercepted),
            Why::Busy => turned_away(f, relay, TurnedAway::Busy),
            Why::NearlyFull => turned_away(f, relay, TurnedAway::NearlyFull),
            Why::TooFast => turned_away(f, relay, TurnedAway::TooFast),
            Why::KeyAtLimit => turned_away(f, relay, TurnedAway::KeyAtLimit),
            Why::AddressAtLimit => turned_away(f, relay, TurnedAway::AddressAtLimit),
            Why::ProofRefused => not_proved(f, relay, NotProved::Refused),
            Why::ProofRefusedUnknown => not_proved(f, relay, NotProved::RefusedUnknown),
            Why::NoMajorInCommon(majors) => not_proved(f, relay, NotProved::NoMajorInCommon(majors)),
            Why::Failed(why) => not_proved(f, relay, NotProved::Failed(why)),
        }
    }
}

/// A relay that nothing reached: each case's own [`Why`], as its words
/// need it.
enum NotReached<'a> {
    Unresolved(&'a Words),
    Blocked { udp: &'a Words, tcp: &'a Words },
    Stalled { udp: &'a Words },
    Unreachable { udp: &'a Words, tcp: &'a Words },
}

/// A relay whose TLS this machine couldn't trust: each case's own [`Why`].
enum Untrusted<'a> {
    NotItsCertificate { udp: &'a Words, certificate: &'a Words },
    Expired(&'a Words),
    Intercepted,
}

/// A relay that turned the connection away at one of its limits: each
/// case's own [`Why`].
enum TurnedAway {
    Busy,
    NearlyFull,
    TooFast,
    KeyAtLimit,
    AddressAtLimit,
}

/// A relay reached that didn't take the proof: each case's own [`Why`].
enum NotProved<'a> {
    Refused,
    RefusedUnknown,
    NoMajorInCommon(&'a Majors),
    Failed(&'a Words),
}

/// The words for a relay that nothing reached: its name, or the paths to
/// it over UDP and TCP.
fn not_reached(f: &mut std::fmt::Formatter<'_>, relay: &str, case: NotReached<'_>) -> std::fmt::Result {
    match case {
        NotReached::Unresolved(why) => write!(
            f,
            "the relay's name {relay} has no address: it may be written wrong, or this machine can't look \
             names up now ({why})"
        ),
        NotReached::Blocked { udp, tcp } => write!(
            f,
            "neither UDP nor TCP to the relay {relay} got through: this network doesn't let the connection out, \
             or the relay isn't there; Yori doesn't go through web proxies, so a network that lets traffic out \
             only through one can't reach a relay (over UDP, {udp}; over TCP, {tcp})"
        ),
        NotReached::Stalled { udp } => write!(
            f,
            "the relay {relay}, or something on the path to it, took this machine's TCP connection and then said \
             nothing in time (over UDP, {udp})"
        ),
        NotReached::Unreachable { udp, tcp } => {
            write!(f, "the relay {relay} can't be reached: over UDP, {udp}; over TCP, {tcp}")
        }
    }
}

/// The words for a relay whose TLS this machine couldn't trust: a
/// certificate that isn't its own or is past its dates, or TLS that
/// something on the way ended.
fn not_the_relays_tls(f: &mut std::fmt::Formatter<'_>, relay: &str, case: Untrusted<'_>) -> std::fmt::Result {
    match case {
        Untrusted::NotItsCertificate { udp, certificate } => write!(
            f,
            "the relay {relay} shows over TCP a certificate that isn't the one this machine was given: something \
             on this network reads encrypted traffic, or the relay isn't the one given (its pin or its \
             certificate changed) ({certificate}; over UDP, {udp})"
        ),
        Untrusted::Expired(why) => write!(
            f,
            "the relay {relay}'s certificate has expired (or isn't good yet), or this machine's clock is wrong \
             ({why})"
        ),
        Untrusted::Intercepted => write!(
            f,
            "something on this network reads encrypted traffic; the relay can't be reached through it (the relay \
             {relay} didn't take this machine's proof of its key, which is bound to the TLS this machine spoke \
             over TCP: that TLS ended before the relay)"
        ),
    }
}

/// The words for a relay that turned the connection away at one of its
/// limits.
fn turned_away(f: &mut std::fmt::Formatter<'_>, relay: &str, case: TurnedAway) -> std::fmt::Result {
    match case {
        TurnedAway::Busy => write!(
            f,
            "the relay {relay} is taking no more connections now: it has as many as it takes, as many that \
             haven't proved a key yet as it takes, or as many of those from this network's address (or a range \
             of addresses it is in), or it remembers as many addresses as it may; trying again shortly may work"
        ),
        TurnedAway::NearlyFull => write!(
            f,
            "the relay {relay} is nearly full, and this network's address (or a range of addresses it is in) \
             already holds its share of it: what is left goes to those that hold less; trying again later may \
             work"
        ),
        TurnedAway::TooFast => write!(
            f,
            "the relay {relay} is turning away new connections from this network's address (or a range of \
             addresses it is in) for now: they come faster than it takes them; trying again shortly may work"
        ),
        TurnedAway::KeyAtLimit => write!(
            f,
            "the relay {relay} turned this machine away: this device's key has as many connections there as it \
             allows"
        ),
        TurnedAway::AddressAtLimit => write!(
            f,
            "the relay {relay} turned this machine away: this network's address (or a range of addresses it is \
             in) has as many connections there as it allows, counting every machine behind it"
        ),
    }
}

/// The words for a relay reached that didn't take this machine's proof
/// of its key, shares no protocol major with it, or broke the protocol.
fn not_proved(f: &mut std::fmt::Formatter<'_>, relay: &str, case: NotProved<'_>) -> std::fmt::Result {
    match case {
        NotProved::Refused => write!(f, "the relay {relay} didn't take this machine's proof of its key"),
        NotProved::RefusedUnknown => {
            write!(
                f,
                "the relay {relay} refused this machine's proof of its key for a reason this release doesn't know"
            )
        }
        NotProved::NoMajorInCommon(majors) => {
            write!(f, "the relay {relay} and this machine speak no protocol major in common: {majors}")
        }
        NotProved::Failed(why) => write!(f, "the relay {relay}: {why}"),
    }
}

impl std::error::Error for ConnectFailed {}
