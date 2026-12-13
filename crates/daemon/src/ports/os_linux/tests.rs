use super::*;
use std::net::TcpListener;

#[test]
fn a_socket_this_process_listens_on_is_held_by_it() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let me = std::process::id();
    let held = held(&[me]).unwrap();
    let address = "127.0.0.1".parse().unwrap();
    assert!(held.contains(&Held { port: yori_proto::Port::at(port, address), pid: me }), "{held:?}");
}

#[test]
fn a_socket_closed_is_held_no_more() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let held = held(&[std::process::id()]).unwrap();
    assert!(held.iter().all(|h| h.port.port != port), "{held:?}");
}
