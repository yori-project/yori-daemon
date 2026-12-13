use super::*;

fn port(port: u16, address: &str) -> Port {
    Port { port, address: address.parse().unwrap() }
}

#[test]
fn only_the_users_own_sockets_are_matched() {
    let listening = [
        Listening { inode: 1, uid: 1000, port: port(3000, "127.0.0.1") },
        Listening { inode: 2, uid: 0, port: port(22, "0.0.0.0") },
    ];
    assert_eq!(of_user(&listening, 1000), BTreeMap::from([(1, port(3000, "127.0.0.1"))]));
}

#[test]
fn a_port_is_held_by_the_processes_holding_its_socket() {
    let sockets = BTreeMap::from([(10, port(5173, "::1")), (11, port(8080, "0.0.0.0"))]);
    let held = held(&sockets, [(7, 10), (7, 99), (8, 10), (9, 12)]);
    assert_eq!(held, [Held { port: port(5173, "::1"), pid: 7 }, Held { port: port(5173, "::1"), pid: 8 }]);
}

#[test]
fn a_socket_link_names_its_inode() {
    assert_eq!(socket_inode(b"socket:[123456]"), Some(123_456));
    assert_eq!(socket_inode(b"pipe:[123456]"), None);
    assert_eq!(socket_inode(b"/dev/null"), None);
    assert_eq!(socket_inode(b"socket:[12a]"), None);
}
