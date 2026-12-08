//! The settings the harness writes in a machine's home are the file the
//! daemon reads, and it reads them as written, with nothing to complain of.

use yori_daemon::settings::{SETTINGS_FILE, Settings};
use yori_scenario::World;

#[tokio::test]
async fn the_settings_the_harness_writes_are_read_by_the_daemon_as_written() {
    yori_scenario::use_end_hooks(crate::hooks());
    let mut w = World::new("settings as the daemon reads them").unwrap();
    let short = w.machine("short").idle_timeout(std::time::Duration::from_secs(3)).await.unwrap();
    w.machines_know_the_relay_as("127.0.0.1:4433".into());
    let relayed = w.machine("relayed").await.unwrap();
    for (m, relay) in [(&short, None), (&relayed, Some("127.0.0.1:4433"))] {
        let text = std::fs::read_to_string(m.home().join(SETTINGS_FILE)).unwrap();
        let (read, problems) = Settings::parse(&text);
        assert!(problems.is_empty(), "{}: {problems:?}", m.name());
        assert_eq!(read.network.relay.address().map(ToString::to_string).as_deref(), relay, "{}", m.name());
    }
    let (read, _) = Settings::parse(&std::fs::read_to_string(short.home().join(SETTINGS_FILE)).unwrap());
    assert_eq!(read.network.idle_timeout, std::time::Duration::from_secs(3));
    w.finish().await.unwrap();
}
