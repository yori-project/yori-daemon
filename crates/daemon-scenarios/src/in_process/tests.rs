//! Tests of in-process machines: each daemon's log, in its own home, every
//! line tagged with its machine.

use super::*;
use yori_scenario::World;

#[tokio::test]
async fn each_in_process_daemon_logs_to_its_own_home_tagged_with_its_machine() {
    yori_scenario::use_end_hooks(crate::hooks());
    let mut w = World::new("two in-process daemons").unwrap();
    let studio = w.machine("studio").in_process().await.unwrap();
    let laptop = w.machine("laptop").in_process().await.unwrap();
    for m in [&studio, &laptop] {
        let log = std::fs::read_to_string(m.home().join("daemon.log")).unwrap();
        let tag = format!("[{}] ", m.name());
        assert!(log.starts_with(&format!("{tag}yori: in-process daemon listening on ")), "{log}");
        assert!(log.lines().all(|l| l.starts_with(&tag)), "{log}");
        let record = w.transcript().machines.into_iter().find(|r| r.name == m.name()).unwrap();
        assert_eq!(record.log, Some(m.home().join("daemon.log")));
    }
    w.finish().await.unwrap();
}

#[test]
fn a_tagged_log_tags_every_line_of_a_message() {
    let root = std::env::temp_dir().join(format!("yori-tagged-log-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("daemon.log");
    let log = tagged_log("studio", &path).unwrap();
    log.write(format_args!("yori: one"));
    log.write(format_args!("yori: two\nand more\n\nlast\n"));
    let again = tagged_log("studio", &path).unwrap();
    again.write(format_args!("appended"));
    let written = std::fs::read_to_string(&path).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(
        written,
        "[studio] yori: one\n[studio] yori: two\n[studio] and more\n[studio]\n[studio] last\n[studio] appended\n"
    );
    assert_eq!(mode, 0o600);
}
