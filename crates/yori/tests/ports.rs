//! `yori ports`, against a real daemon in a scratch home: a server a
//! terminal's program runs is listed after the terminal's address, and with
//! `--all` among every port the user's programs listen on.

use crate::support::eventually_blocking;
use crate::support::machine::{Machine, WAIT, start, text};

/// A server on a port the system picks, saying which.
const SERVER: &str = r#"exec perl -MIO::Socket::INET -e '
my $s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => 0, Listen => 5) or die "server: $!";
$| = 1;
print "listening on port ", $s->sockport, ".\n";
while (my $c = $s->accept) { close $c }
'"#;

#[test]
fn a_terminals_server_is_listed_after_its_address_and_among_every_port() {
    let m = Machine::start();
    let server = start(&m, SERVER);
    let port = eventually_blocking(WAIT, || {
        let screen = text(&m.yori(&["read", &server]).stdout);
        let said = screen.split("listening on port ").nth(1).and_then(|r| r.split('.').next());
        said.and_then(|port| port.parse::<u16>().ok()).ok_or(screen)
    })
    .unwrap_or_else(|screen| panic!("the server never said its port: {screen}"));

    let line = format!("{server}\t127.0.0.1:{port}");
    eventually_blocking(WAIT, || {
        let out = m.yori(&["ports"]);
        let listed = text(&out.stdout);
        if out.status.success() && listed.lines().any(|l| l == line) { Ok(()) } else { Err(format!("{out:?}")) }
    })
    .unwrap_or_else(|out| panic!("{line:?} was never listed: {out}"));

    let out = m.yori(&["ports", "--all"]);
    assert!(out.status.success(), "{out:?}");
    let every = text(&out.stdout);
    assert!(every.lines().any(|l| l == format!("127.0.0.1:{port}")), "{every}");
    assert!(m.yori(&["kill", &server]).status.success());
}

fn key_of(m: &Machine) -> String {
    let out = m.yori(&["key", "--json"]);
    assert!(out.status.success(), "{out:?}");
    let key: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    key["key"].as_str().unwrap().to_string()
}

#[test]
fn ports_on_another_machine_names_it_with_on_and_refuses_a_positional_argument() {
    let laptop = Machine::start();
    let studio = Machine::start();
    assert!(studio.yori(&["trust", "add", "--device", &key_of(&laptop), "--name", "laptop"]).status.success());
    let net: serde_json::Value = serde_json::from_slice(&studio.yori(&["net", "--json"]).stdout).unwrap();
    let at = net["listening"][0].as_str().expect("listening once it trusts someone").to_string();
    assert!(laptop.yori(&["machines", "add", "studio", &at, "--key", &key_of(&studio)]).status.success());

    let server = start(&studio, SERVER);
    let port = eventually_blocking(WAIT, || {
        let screen = text(&studio.yori(&["read", &server]).stdout);
        let said = screen.split("listening on port ").nth(1).and_then(|r| r.split('.').next());
        said.and_then(|port| port.parse::<u16>().ok()).ok_or(screen)
    })
    .unwrap_or_else(|screen| panic!("the server never said its port: {screen}"));

    let line = format!("{server}\t127.0.0.1:{port}");
    eventually_blocking(WAIT, || {
        let out = laptop.yori(&["ports", "--on", "studio"]);
        let listed = text(&out.stdout);
        if out.status.success() && listed.lines().any(|l| l == line) { Ok(()) } else { Err(format!("{out:?}")) }
    })
    .unwrap_or_else(|out| panic!("{line:?} was never listed via --on studio: {out}"));

    for args in [&["ports", "--on", "studio", "--all"][..], &["ports", "--all", "--on", "studio"][..]] {
        let out = laptop.yori(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        let every = text(&out.stdout);
        assert!(every.lines().any(|l| l == format!("127.0.0.1:{port}")), "{args:?}: {every}");
    }

    // A positional machine name is refused: only `--on <machine>` names another machine.
    let positional = laptop.yori(&["ports", "studio"]);
    assert!(!positional.status.success(), "positional machine should be refused: {positional:?}");
    let stderr = text(&positional.stderr);
    assert!(stderr.contains("unexpected argument") && stderr.contains("studio"), "{stderr}");

    assert!(studio.yori(&["kill", &server]).status.success());
}
