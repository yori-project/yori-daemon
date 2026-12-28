//! A client of this machine's daemon follows the build it runs through
//! `Client::build()`: every restart ends the client's connection (a
//! restart in place closes it at the exec), and the welcome on the next
//! one says the new build, told through the watch with nothing asked.

use super::{Machine, WAIT, build_id};
use std::path::Path;
use tokio::time::timeout;
use yori_client::{BuildTold, Client, Options};

#[tokio::test(flavor = "multi_thread")]
async fn a_clients_build_follows_a_hand_over_onto_a_new_build() {
    let m = Machine::new();
    let (old, new) = (m.build(1), m.build(2));
    m.start_daemon(&old);
    let client = connected(&m, &old).await;
    let mut build = client.build();
    assert_eq!(build.now().map(|b| b.build), Some(build_id(&old)), "as its welcome said it");

    restarted_by(&m, &new);
    told_the_build(&mut build, &build_id(&new)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clients_build_follows_a_restart_in_place_onto_a_new_build() {
    let m = Machine::new();
    m.start_service_daemon(1);
    let old = build_id(&m.installed());
    let client = connected(&m, &m.installed()).await;
    let mut build = client.build();
    assert_eq!(build.now().map(|b| b.build), Some(old), "as its welcome said it");

    let installed = m.install(2, true);
    restarted_by(&m, &installed);
    told_the_build(&mut build, &build_id(&installed)).await;
}

/// A client of `m`'s daemon, which runs already, as the app makes one:
/// `yori` (to start a daemon, which none of these tests needs) is `bin`.
pub(super) async fn connected(m: &Machine, bin: &Path) -> Client {
    let mut options = Options::new(&m.home);
    options.name = Some("alice".into());
    options.yori = Some(bin.to_path_buf());
    let env = m.cmd(bin).get_envs().filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned()))).collect();
    options.env = Some(env);
    timeout(WAIT, Client::connect_with(options)).await.expect("connecting timed out").expect("connected")
}

/// `bin restart` on `m`, as an update runs it: it must succeed.
pub(super) fn restarted_by(m: &Machine, bin: &Path) {
    let out = m.cmd(bin).arg("restart").output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
}

/// `build` tells `wanted` as what its daemon runs, perhaps after saying
/// none while the client was without a connection.
async fn told_the_build(build: &mut BuildTold, wanted: &str) {
    let mut heard = Vec::new();
    loop {
        let next = timeout(WAIT, build.next()).await;
        let told = next.unwrap_or_else(|_| panic!("build {wanted} never told; told {heard:?}")).expect("shut down");
        let said = told.map(|b| b.build);
        if said.as_deref() == Some(wanted) {
            return;
        }
        heard.push(said);
    }
}
