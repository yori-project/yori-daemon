//! The daemon's build in major 1: its release, build id and how it was
//! made, as its stamped version says them, alike in its welcome and its
//! status.

use super::{ClientMsg, One, Scratch, ServerMsg, daemon_in};
use yori_daemon::version;
use yori_proto::Made;

#[tokio::test]
async fn the_welcome_and_the_status_say_the_build_as_the_stamped_version_does() {
    // Each test runs in a process of its own: the version said here is
    // this one's alone.
    version::set("0.1.3+a1b2c3d.local");
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let build = kai.welcome.build.clone();
    assert_eq!((build.release.as_str(), &build.made), ("0.1.3", &Made::Local { commit: "a1b2c3d".into() }));
    let ServerMsg::Status { status, .. } = kai.ask(|id| ClientMsg::Status { id }).await else { panic!("status") };
    assert_eq!(status.build, build, "the status says it as the welcome does");
}
