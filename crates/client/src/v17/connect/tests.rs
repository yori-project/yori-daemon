use super::*;

/// What "nothing takes a connection
/// there yet" is, which leaves a machine whose daemon said it was
/// restarting connecting.
#[test]
fn nothing_takes_a_connection_where_nothing_listens_or_answers_or_a_daemon_takes_none() {
    // What "nothing takes a connection there yet" is: nothing
    // listening or answering, and a daemon that takes none now (the
    // old one, between letting go and exiting); never what a machine
    // answers of itself.
    use yori_net::quic::DialError;
    assert!(none_taken(&DialError::NoAnswer("no answer".into())));
    assert!(none_taken(&DialError::NotListening("nothing listens there".into())));
    assert!(none_taken(&DialError::Busy("it is too busy to take a connection now".into())));
    // One address that never worked beside the one that did.
    assert!(none_taken(&DialError::Partly("dev (nothing listens there), old.invalid (no such host)".into())));
    assert!(!none_taken(&DialError::WrongKey("it answered with key 4f2c…a91e".into())));
    assert!(!none_taken(&DialError::Unreachable("it doesn't speak this protocol".into())));
}

#[test]
fn it_speaks_the_version_the_protocol_crate_defines() {
    assert_eq!(VERSION, proto::PROTOCOL_VERSION);
}
