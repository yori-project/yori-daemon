//! Another machine's daemon through the client in major 1: an Editor, a
//! member of a session there and not its owner, dials it across loopback,
//! settles major 1 by the connection's protocol name and asks to drive a
//! terminal of the session, which its driver hands over. The role is the
//! one the machine's trust store gives the member's key, never one a
//! message says.

use super::{attach, in_major_one, start};
use crate::support::{Machine, member, until_listed, within};
use yori_client::{Client, Event, Role};
use yori_proto::major::Major;

#[tokio::test]
async fn an_editor_of_another_machine_reaches_it_in_major_one_and_drives_a_terminal_of_the_session() {
    let studio = Machine::new();
    let alice = in_major_one(&studio, "alice").await;
    let started = start(&alice, &["/bin/cat"]).await;
    let (bobs, name) = member::joined_as_editor(&studio, &alice, &started.session, "bob").await;

    let reaching = Client::connect_to_with(bobs.options("bob"), &name);
    let bob = within("reaching studio", reaching).await.expect("reached studio");
    assert_eq!(bob.major_for_tests(), Some(Major::One), "settled on major 1 by its protocol name");
    let mut list = bob.sessions().await.unwrap();
    until_listed(&mut list, "the session, with bob an Editor there", |s| {
        s.iter().any(|x| x.id == started.session && x.role == Some(Role::Editor))
    })
    .await;
    assert!(!list.now().iter().any(|x| x.id != started.session), "a member sees only the sessions given to them");

    let mut watching = attach(&alice, &started.terminal).await;
    let mut driving = attach(&bob, &started.terminal).await;
    // An Editor asks the driver, who hands the terminal over.
    driving.attachment.take().expect("an Editor may ask to drive");
    let mut asker = None;
    watching
        .until("bob asking to drive", |e| match e {
            Event::Asking(asking) => {
                asker = asking.iter().find(|m| m.name == "bob" && m.role == Role::Editor).map(|m| m.id);
                asker.is_some()
            }
            _ => false,
        })
        .await;
    watching.attachment.give(asker.unwrap()).unwrap();
    driving.until("driving", |e| matches!(e, Event::Driver(Some(d)) if d.is_you)).await;
    driving.attachment.input("typed by an editor\r").unwrap();
    driving.until_shows("typed by an editor").await;
    watching.until_shows("typed by an editor").await;
}
