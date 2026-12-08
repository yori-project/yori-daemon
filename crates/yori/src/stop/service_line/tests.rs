//! The advisory line: whose arguments say a manager started it, and what
//! is said.

use super::*;

fn args(line: &str) -> Vec<String> {
    line.split(' ').map(str::to_string).collect()
}

#[test]
fn a_daemon_started_with_service_was_started_by_its_manager() {
    assert!(started_by_its_manager(&args("/home/u/.local/bin/yori daemon --service")));
    let in_place = "/home/u/.yori/builds/b/yori daemon --service --in-place 3,4,0 --installed /home/u/.local/bin/yori";
    assert!(started_by_its_manager(&args(in_place)));
}

#[test]
fn a_daemon_started_without_it_was_not() {
    assert!(!started_by_its_manager(&args("/home/u/.local/bin/yori daemon")));
    assert!(!started_by_its_manager(&args("/home/u/.local/bin/yori daemon --after-handover")));
    assert!(!started_by_its_manager(&args("--service")), "the program itself is not an argument");
    assert!(!started_by_its_manager(&[]));
}

#[test]
fn each_line_is_said_as_approved() {
    let unit = ServiceLine::Unit("yori-daemon.service".into());
    assert_eq!(
        unit.said(),
        "it was started by its service manager: systemctl --user start yori-daemon.service starts it again under \
         that manager"
    );
    let agent = ServiceLine::Agent { domain: "gui/501".into(), label: "yori-daemon".into() };
    assert_eq!(
        agent.said(),
        "it was started by its service manager: launchctl kickstart gui/501/yori-daemon starts it again under that \
         manager"
    );
    assert_eq!(
        ServiceLine::Unnamed.said(),
        "it was started by its service manager: start it again through that manager"
    );
}

#[test]
fn a_daemon_that_said_no_manager_started_it_gets_no_line() {
    assert_eq!(from_its_word(ServiceStart::Unmanaged), None);
    assert_eq!(from_its_word(ServiceStart::Unnamed), Some(ServiceLine::Unnamed));
    let unit = ServiceStart::Unit("my-own.service".into());
    assert_eq!(from_its_word(unit), Some(ServiceLine::Unit("my-own.service".into())));
}
