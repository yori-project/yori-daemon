//! Machines, trust and invites through the client in major 1: an invite
//! made, a join asked and confirmed and its end, who may connect then,
//! the machine the joiner's home dials since, and a machine added that
//! every list of them hears.

use super::{in_major_one, start};
use crate::support::{Machine, member, within};

#[tokio::test]
async fn an_owner_in_major_one_invites_and_sees_who_joined_and_their_home_dials_it_since() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    let started = start(&one, &["/bin/cat"]).await;
    // The invite made, the join asked, confirmed and ended, in major 1.
    let (bobs, name) = member::joined_as_editor(&m, &one, &started.session, "bob").await;

    let trusted = within("who may connect", one.trust()).await.expect("trust");
    let bob = trusted.members.iter().find(|b| b.name == "bob").expect("bob is a member");
    assert_eq!(bob.sessions.len(), 1, "{bob:?}");
    let invites = within("the invites", one.invites()).await.expect("invites");
    assert!(invites.is_empty(), "used, so no longer live: {invites:?}");

    let bob_one = in_major_one(&bobs, "bob").await;
    let machines = within("bob's machines", bob_one.machines()).await.expect("machines");
    let here = within("this machine's key", one.key()).await.expect("key");
    let dialed = machines.iter().find(|d| d.name == name).expect("bob's home dials it");
    assert_eq!(dialed.fingerprint, here.fingerprint);
}

#[tokio::test]
async fn a_machine_added_in_major_one_reaches_every_list_of_them() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    let mut list = one.machine_list();
    let first = within("the first list", list.next()).await.expect("read once");
    assert!(first.is_empty(), "{first:?}");
    // A fresh snapshot tells who has access too: so this hears whether
    // the listing was taken afresh, as it is for a change it can't read.
    let mut access = one.access_changes();

    let (studio, at) = (yori_net::DeviceKey::generate().unwrap().public().to_string(), ["192.0.2.7:4710".into()]);
    let added = within("adding a machine", one.add_machine(&studio, "studio", &at)).await.expect("added");
    assert_eq!(added.name, "studio");
    let heard = async {
        loop {
            let machines = list.next().await.expect("the client is up");
            if machines.iter().any(|d| d.name == "studio") {
                return;
            }
        }
    };
    within("the list to hear it", heard).await;
    // Heard as the change it is, carried in major 1: no snapshot since.
    let afresh = tokio::time::timeout(std::time::Duration::from_millis(300), access.next()).await;
    assert!(afresh.is_err(), "the listing was taken afresh to hear it");
}
