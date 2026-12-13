//! Forwards and ports through the client crate, against a real daemon in
//! a scratch home: an Owner's client is told the forwards its daemon holds
//! as it is welcomed, none while no daemon answers, and the next daemon's
//! once it does; a forward the daemon can't open is refused in its
//! words with nothing told changed; and the ports a terminal's server
//! listens on, and every port of the user's programs, are told.

use crate::support::{Machine, find, until_listed, within};
use std::net::{Ipv4Addr, TcpListener};
use yori_client::{Error, Size, StartTerminal};

/// A server that listens on a port of the system's choosing, says it as
/// `port <n>` once, and then says nothing.
const SERVER: &str = "import socket, time
s = socket.socket()
s.bind((\"127.0.0.1\", 0))
s.listen()
print(\"port\", s.getsockname()[1], flush=True)
time.sleep(120)";

#[tokio::test]
async fn an_owner_is_told_the_forwards_and_a_forward_refused_is_in_the_daemons_words() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let mut told = alice.forward_list();
    let first = match told.now() {
        Some(list) => list,
        None => within("the forwards told", told.next()).await.expect("the client is running").expect("told"),
    };
    assert_eq!(first, Vec::new(), "a fresh daemon holds none");
    let refused = within("forwarding", alice.forward("build", 3000, None)).await;
    let words = "no machine is called \"build\"";
    assert!(matches!(&refused, Err(Error::Refused(why)) if why.contains(words)), "{refused:?}");
    let stopped = within("stopping", alice.stop_forward("build", 3000)).await;
    assert!(matches!(&stopped, Err(Error::Refused(why)) if why.contains(words)), "{stopped:?}");
    assert_eq!(within("listing", alice.forwards()).await, Ok(Vec::new()));
    assert_eq!(told.now(), Some(Vec::new()), "nothing was opened");
}

/// The forwards an Owner's daemon tells end with it: none is told while
/// it is gone, and the daemon that answers next tells its own.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_daemon_stopping_leaves_no_forwards_told_and_the_next_tells_its_own() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let mut told = alice.forward_list();
    if told.now().is_none() {
        within("the forwards told", told.next()).await.expect("the client is running");
    }
    assert_eq!(told.now(), Some(Vec::new()), "a fresh daemon holds none");
    let stopped = m.stop_daemon();
    assert_eq!(within("the daemon gone", told.next()).await, Some(None), "none told while no daemon answers");
    assert_eq!(within("the next daemon's", told.next()).await, Some(Some(Vec::new())), "the next daemon's own");
    assert_ne!(m.daemon(), Some(stopped), "told by another daemon");
}

#[tokio::test]
async fn the_ports_a_terminals_server_listens_on_are_told_and_every_port_of_the_users_programs() {
    let m = Machine::new();
    let alice = m.connect("alice").await;
    let mut list = alice.sessions().await.unwrap();
    let server = StartTerminal {
        session: None,
        folder: None,
        command: Some(vec!["python3".into(), "-c".into(), SERVER.into()]),
        size: Size { cols: 80, rows: 24 },
        keep: Some(false),
        conversation: None,
    };
    let started = within("starting the server", alice.start(server)).await.expect("started");
    let told = until_listed(&mut list, "the server's port", |s| {
        find(s, &started.terminal).is_some_and(|t| !t.ports.is_empty())
    })
    .await;
    let ports = &find(&told, &started.terminal).unwrap().ports;
    assert!(ports.iter().all(|p| p.address == Ipv4Addr::LOCALHOST), "{ports:?}");

    let mine = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = mine.local_addr().unwrap().port();
    let every = within("every port", alice.ports()).await.expect("an owner is told them");
    assert!(every.iter().any(|p| p.port == port), "{port} not among {every:?}");
    assert!(every.iter().any(|p| p.port == ports[0].port), "the server's {ports:?} not among {every:?}");
    within("ending the server", alice.end(&started.terminal)).await.unwrap();
}
