use super::*;

#[test]
fn an_ssh_address_is_never_empty_long_spaced_or_an_option_and_a_port_never_0() {
    // Hex of an odd length, or shorter than 8, or not only hex, is a host.
    for ok in [
        "alice@build",
        "build",
        "alice@[::1]",
        "a@b.example",
        &"h".repeat(MAX_SSH_ADDRESS),
        "deadbee",
        "cafe",
        "c0ffee-1",
    ] {
        assert_eq!(ssh_address_problem(ok), None, "{ok}");
    }
    for (bad, why) in [
        ("", "empty"),
        ("-oProxyCommand=sh", "a dash"),
        ("alice@build box", "spaces"),
        ("alice@build\t", "spaces"),
        ("a\u{7}b", "control"),
        ("alice@bu\u{202e}ild", "printable ASCII"),
        ("alice@\u{200b}build", "printable ASCII"),
        ("\u{feff}alice@build", "printable ASCII"),
        ("alice@bü", "printable ASCII"),
        ("7b22686f7374223a222d6f227d", "hex digits"),
        ("deadbeef", "hex digits"),
        (&"h".repeat(MAX_SSH_ADDRESS + 1), "255 bytes"),
    ] {
        let said = ssh_address_problem(bad).unwrap_or_else(|| panic!("{bad:?} let through"));
        assert!(said.contains(why), "{bad:?}: {said}");
    }
    let at = |port| SshAddress { address: "alice@build".into(), port };
    assert_eq!(ssh_problem(&at(None)), None);
    assert_eq!(ssh_problem(&at(Some(1))), None);
    assert_eq!(ssh_problem(&at(Some(65535))), None);
    assert!(ssh_problem(&at(Some(0))).unwrap().contains("1 to 65535"));
    assert!(ssh_problem(&SshAddress { address: "-x".into(), port: Some(22) }).is_some());
}
