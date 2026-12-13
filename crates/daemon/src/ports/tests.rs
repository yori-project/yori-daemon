use super::*;
use std::sync::Arc;

/// Lookups that find nothing, logging into the returned lines.
fn logged() -> (Lookups, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let into = lines.clone();
    let log = Log::to(move |line| into.lock().unwrap().push(line.to_string()));
    (Lookups::finding(log, Box::new(|_| Ok(Vec::new()))), lines)
}

#[test]
fn every_different_failure_is_said_and_the_same_one_not_again_at_once() {
    let (lookups, lines) = logged();
    lookups.said(&io::Error::other("no netlink"));
    lookups.said(&io::Error::other("no netlink"));
    lookups.said(&io::Error::other("a terminal has more than 4096 processes"));
    lookups.said(&io::Error::other("no netlink"));
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].contains("no netlink") && lines[1].contains("4096") && lines[2].contains("no netlink"));
}

#[test]
fn the_same_failure_is_said_again_once_a_while_has_passed() {
    let at = Instant::now();
    let last = Said { why: "no netlink".into(), at };
    assert!(!says_again(Some(&last), "no netlink", at + Duration::from_secs(59)));
    assert!(says_again(Some(&last), "no netlink", at + SAY_AGAIN_AFTER));
    assert!(says_again(Some(&last), "another", at));
    assert!(says_again(None, "no netlink", at));
}

#[test]
fn attach_programs_fills_listening_process_name() {
    let me = std::process::id();
    let mut held = vec![Held { port: Port::at(8765, std::net::Ipv4Addr::LOCALHOST.into()), pid: me }];
    attach_programs(&mut held);
    assert!(held[0].port.program.as_ref().is_some_and(|p| !p.name.is_empty()), "{held:?}");
}
