//! What a daemon writes of how it was started, and the unit read from a
//! cgroup.

use super::*;

#[test]
fn each_way_of_starting_reads_back_as_written() {
    let ways = [
        ServiceStart::Unit("yori-daemon.service".into()),
        ServiceStart::Agent("yori-daemon".into()),
        ServiceStart::Unnamed,
        ServiceStart::Unmanaged,
    ];
    for way in ways {
        let text = way.text_for(812);
        assert!(text.starts_with("812\n"), "the pid line, as the lock's: {text:?}");
        assert_eq!(ServiceStart::parse(&text), Some((812, way)));
    }
}

#[test]
fn what_isnt_written_so_reads_as_nothing() {
    for text in ["", "812\n", "812\nunit \n", "812\nservice x\n", "812\nmaybe\n", "pid\nnone\n"] {
        assert_eq!(ServiceStart::parse(text), None, "{text:?}");
    }
}

#[test]
fn only_the_daemon_that_wrote_it_is_believed() {
    let home = std::env::temp_dir().join(format!("yori-service-start-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    ServiceStart::Unnamed.write(&home, 812).unwrap();
    assert_eq!(ServiceStart::read(&home, 812), Some(ServiceStart::Unnamed));
    assert_eq!(ServiceStart::read(&home, 990), None, "a pid it doesn't name");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_unit_is_the_innermost_service_but_the_user_managers() {
    let unit = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/yori-daemon.service\n";
    assert_eq!(unit_in_cgroup(unit).as_deref(), Some("yori-daemon.service"));
}

#[test]
fn a_unit_outside_the_users_manager_is_no_unit_of_theirs() {
    // `systemctl --user` can't start a system unit.
    let system = "0::/system.slice/yori.service\n";
    assert_eq!(unit_in_cgroup(system), None);
    let session = "0::/user.slice/user-1000.slice/session-3.scope\n";
    assert_eq!(unit_in_cgroup(session), None);
}

#[test]
fn a_scope_or_the_user_manager_alone_is_no_unit() {
    let scope = "0::/user.slice/user-1000.slice/user@1000.service/yori.slice/yori-daemon-1a2b.scope\n";
    assert_eq!(unit_in_cgroup(scope), None);
    let manager = "0::/user.slice/user-1000.slice/user@1000.service\n";
    assert_eq!(unit_in_cgroup(manager), None);
    let nothing = "0::/\n";
    assert_eq!(unit_in_cgroup(nothing), None);
}

#[test]
fn the_legacy_hierarchy_is_read_by_its_systemd_line() {
    let legacy = "12:cpu,cpuacct:/user.slice\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/\
                  yori-daemon.service\n";
    assert_eq!(unit_in_cgroup(legacy).as_deref(), Some("yori-daemon.service"));
}

/// The pid `daemon.started`'s golden files name.
const GOLDEN_PID: u32 = 4242;

/// `daemon.started`, a file kept as it is, which `yori stop` of one
/// release reads of a daemon of another: written for each way a daemon is
/// started, and read back from its golden file.
#[test]
fn as_is_daemon_started() {
    let ways = [
        ("unit", ServiceStart::Unit("yori-daemon.service".into())),
        ("agent", ServiceStart::Agent("yori-daemon".into())),
        ("manager", ServiceStart::Unnamed),
        ("none", ServiceStart::Unmanaged),
    ];
    let golden = crate::golden::folder();
    for (name, way) in ways {
        let file = format!("daemon-started/{name}.started");
        golden.check(&file, way.text_for(GOLDEN_PID).as_bytes());
        let kept = String::from_utf8(golden.read(&file)).unwrap();
        assert_eq!(ServiceStart::parse(&kept), Some((GOLDEN_PID, way)), "{file}: read otherwise");
    }
}
