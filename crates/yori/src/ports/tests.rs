use super::*;
use yori_proto::{TerminalInfo, TerminalState};

fn terminal(number: u32, ports: Vec<Port>) -> TerminalInfo {
    TerminalInfo {
        id: u64::from(number),
        number,
        name: None,
        command: "sh".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
        ports,
    }
}

fn session(name: &str, terminals: Vec<TerminalInfo>) -> SessionInfo {
    SessionInfo {
        id: 1,
        name: name.into(),
        members: Vec::new(),
        terminals,
        structure: Default::default(),
        role: None,
        shared: false,
    }
}

fn port(port: u16, address: &str) -> Port {
    Port { port, address: address.parse().unwrap() }
}

#[test]
fn each_port_is_a_line_after_its_terminals_address() {
    let api = session("api", vec![terminal(1, vec![port(5173, "127.0.0.1"), port(5173, "::1")]), terminal(2, vec![])]);
    let web = session("web", vec![terminal(1, vec![port(8080, "0.0.0.0")])]);
    assert_eq!(terminals_ports(&[api, web]), ["api/1\t127.0.0.1:5173", "api/1\t[::1]:5173", "web/1\t0.0.0.0:8080"]);
}

#[test]
fn with_no_ports_it_says_who_is_told_them() {
    let lines = terminals_ports(&[session("api", vec![terminal(1, vec![])])]);
    assert_eq!(lines, ["no terminal's programs listen on a TCP port (only an owner of the machine is told them)"]);
}
