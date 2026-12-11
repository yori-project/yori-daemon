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
