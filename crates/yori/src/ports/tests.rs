use super::*;
use yori_client::{Role, SessionId, Size, Terminal, TerminalId, TerminalState};

fn terminal(name: &str, ports: Vec<Port>) -> Terminal {
    Terminal {
        id: TerminalId::new(format!("#{name}")),
        session: SessionId::new("s"),
        name: name.into(),
        folder: None,
        command: "sh".into(),
        title: None,
        size: Size::new(80, 24),
        state: TerminalState::Running,
        driver: None,
        watchers: Vec::new(),
        keep: false,
        program: None,
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
        ports,
        mic_ready: false,
    }
}

fn session(name: &str, terminals: Vec<Terminal>) -> Session {
    Session {
        id: SessionId::new(name),
        name: name.into(),
        terminals,
        structure: Default::default(),
        role: Role::Owner,
        shared: false,
    }
}

fn port(port: u16, address: &str) -> Port {
    Port::at(port, address.parse().unwrap())
}

#[test]
fn each_port_is_a_line_after_its_terminals_address() {
    let api =
        session("api", vec![terminal("1", vec![port(5173, "127.0.0.1"), port(5173, "::1")]), terminal("2", vec![])]);
    let web = session("web", vec![terminal("build", vec![port(8080, "0.0.0.0")])]);
    assert_eq!(terminals_ports(&[api, web]), ["api/1\t127.0.0.1:5173", "api/1\t[::1]:5173", "web/build\t0.0.0.0:8080"]);
}

#[test]
fn with_no_ports_it_says_who_is_told_them() {
    let lines = terminals_ports(&[session("api", vec![terminal("1", vec![])])]);
    assert_eq!(lines, ["no terminal's programs listen on a TCP port (only an owner of the machine is told them)"]);
}

#[test]
fn every_port_is_a_line_or_why_there_are_none() {
    assert_eq!(every_port(&[port(5173, "127.0.0.1"), port(22, "0.0.0.0")]), ["127.0.0.1:5173", "0.0.0.0:22"]);
    assert_eq!(every_port(&[]), ["no program of yours listens on a TCP port there"]);
}
