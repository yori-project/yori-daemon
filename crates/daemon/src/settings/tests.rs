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
