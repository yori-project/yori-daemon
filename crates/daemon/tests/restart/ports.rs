//! A terminal's ports are told however the daemon comes to show it: one it
//! started, one it adopted across a restart, and one whose holder it
//! reached again after showing it unreachable. None writes output once
//! the daemon shows it, so only the daemon taking it over looks.

use super::*;

/// A server that listens on a port of the system's choosing, says it as
/// `port <n>` once, and then says nothing.
const SERVER: &str = "exec python3 -c 'import socket, time
s = socket.socket()
s.bind((\"127.0.0.1\", 0))
s.listen()
print(\"port\", s.getsockname()[1], flush=True)
time.sleep(120)'";

/// Start [`SERVER`] as session `name`'s terminal: the port it said.
async fn start_server(c: &mut Client, name: &str) -> u16 {
    c.create(name, &["/bin/sh", "-c", SERVER]).await;
    c.attach(name).await;
    c.until_screen_shows("port ").await;
    let said = c.screen.text();
    let port = said.split("port ").nth(1).and_then(|rest| rest.split_whitespace().next());
    port.and_then(|p| p.parse().ok()).unwrap_or_else(|| panic!("no port said: {said:?}"))
}

/// Wait until `d` tells `address` listens on `port` alone.
async fn until_told(d: &Arc<Daemon>, address: &str, port: u16) {
    let told = eventually(WAIT, async || {
        let ports = d.ports_told(address);
        holds(ports.as_ref().is_some_and(|p| p.iter().map(|p| p.port).eq([port]))).map_err(|()| ports)
    });
    told.await.unwrap_or_else(|last| panic!("{address} never told it listens on {port}: told {last:?}"));
}

#[tokio::test]
async fn a_terminal_started_is_told_the_port_its_server_listens_on() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    let port = start_server(&mut alice, "api").await;
    until_told(&d, "api", port).await;
    alice.end("api").await;
}

#[tokio::test]
async fn a_terminal_adopted_across_a_restart_is_told_its_port_with_no_output_since() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let port = start_server(&mut alice, "api").await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    until_told(&new, "api", port).await;
    Client::connect(&new).await.end("api").await;
}

/// Shown unreachable from its saved screen with no record left, so nothing
/// says which processes are its until its holder answers.
#[tokio::test]
async fn a_terminal_whose_holder_is_reached_again_is_told_its_port() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    let port = start_server(&mut alice, "api").await;
    assert!(matches!(alice.hand_over(build("bbbbbbbbbbbb"), false, false).await, ServerMsg::HandoverOk { .. }));
    state::save_terminals(&home.0, &state::Terminals::default(), &mut Default::default()).unwrap();
    let socket = holder_socket(&home.0);
    let real = home.0.join("real.sock");
    std::fs::rename(&socket, &real).unwrap();
    let proxy = Proxy::start(&socket, real);
    proxy.forward.store(false, Ordering::SeqCst);

    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    bob.status_until(|s| s.terminals.first().is_some_and(|t| t.unreachable)).await;
    assert_eq!(new.ports_told("api"), Some(Vec::new()), "told before its holder answered");

    let tried = proxy.accepted();
    proxy.forward.store(true, Ordering::SeqCst);
    proxy.until_accepted(tried + 1).await;
    bob.status_until(all_answering).await;
    until_told(&new, "api", port).await;
    bob.end("api").await;
    proxy.task.abort();
}
