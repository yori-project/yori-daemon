//! Why a machine got no proved connection to a relay, told apart where the
//! transports are and carried as this value to whatever shows it, which goes by
//! the case and never reads the words (D27). The words say only what is true of
//! each case: where the machine can't tell two causes apart, it names both.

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
        let relay = &self.relay;
        match &self.why {
            Why::Unresolved(why) => write!(
                f,
                "the relay's name {relay} has no address: it may be written wrong, or this machine can't look \
                 names up now ({why})"
            ),
            Why::Blocked { udp, tcp } => write!(
                f,
                "neither UDP nor TCP to the relay {relay} got through: this network doesn't let the connection out, \
                 or the relay isn't there; Yori doesn't go through web proxies, so a network that lets traffic out \
                 only through one can't reach a relay (over UDP, {udp}; over TCP, {tcp})"
            ),
            Why::Stalled { udp } => write!(
                f,
                "the relay {relay}, or something on the path to it, took this machine's TCP connection and then said \
                 nothing in time (over UDP, {udp})"
            ),
            Why::NotItsCertificate { udp, certificate } => write!(
                f,
                "the relay {relay} shows over TCP a certificate that isn't the one this machine was given: something \
                 on this network reads encrypted traffic, or the relay isn't the one given (its pin or its \
                 certificate changed) ({certificate}; over UDP, {udp})"
            ),
            Why::Expired(why) => write!(
                f,
                "the relay {relay}'s certificate has expired (or isn't good yet), or this machine's clock is wrong \
                 ({why})"
            ),
            Why::Intercepted => write!(
                f,
                "something on this network reads encrypted traffic; the relay can't be reached through it (the relay \
                 {relay} didn't take this machine's proof of its key, which is bound to the TLS this machine spoke \
                 over TCP: that TLS ended before the relay)"
            ),
            Why::Busy => write!(
                f,
                "the relay {relay} is taking no more connections now: it has as many as it takes, as many that \
                 haven't proved a key yet as it takes, or as many of those from this network's address (or a range \
                 of addresses it is in), or it remembers as many addresses as it may; trying again shortly may work"
            ),
            Why::NearlyFull => write!(
                f,
                "the relay {relay} is nearly full, and this network's address (or a range of addresses it is in) \
                 already holds its share of it: what is left goes to those that hold less; trying again later may \
                 work"
            ),
            Why::TooFast => write!(
                f,
                "the relay {relay} is turning away new connections from this network's address (or a range of \
                 addresses it is in) for now: they come faster than it takes them; trying again shortly may work"
            ),
            Why::KeyAtLimit => write!(
                f,
                "the relay {relay} turned this machine away: this device's key has as many connections there as it \
                 allows"
            ),
            Why::AddressAtLimit => write!(
                f,
                "the relay {relay} turned this machine away: this network's address (or a range of addresses it is \
                 in) has as many connections there as it allows, counting every machine behind it"
            ),
            Why::ProofRefused => write!(f, "the relay {relay} didn't take this machine's proof of its key"),
            Why::Unreachable { udp, tcp } => {
                write!(f, "the relay {relay} can't be reached: over UDP, {udp}; over TCP, {tcp}")
            }
            Why::Failed(why) => write!(f, "the relay {relay}: {why}"),
        }
    }
}

impl std::error::Error for ConnectFailed {}
