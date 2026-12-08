//! Where a home stands, read from its files and the machine's status: each
//! standing the status tells, against what the home holds.

use crate::chat::{Info, Now, Standing as ToldStanding};
use crate::session_chat::folder::clients::ClientId;
use crate::session_chat::scratch::ScratchHome;
use crate::session_chat::status::Standing;
use crate::session_chat::work::look::{Look, Told};
use crate::session_chat::work::step::{Place, Step};
use std::sync::Arc;
use yori_chat::{Clock, RelayKey, Time};

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> Time {
        Time::from_unix_millis(1_800_000_000_000)
    }
}

/// What this home does about the chat told as `chat`, in a step of
/// its own, as a client does it.
fn look(place: &Place, relay: &[u8], chat: Option<&Info>) -> Look {
    let step = Step::begin(place, Arc::new(Fixed)).unwrap();
    let next = [9; 16];
    let relay = relay.to_vec();
    let chat = chat.map_or(Now::None { relay: relay.clone(), next }, |info| Now::Open { relay, info: info.clone() });
    step.look(&Told { chat: &chat, dialed: None }).unwrap()
}

fn held(place: &Place) -> Option<Vec<u8>> {
    Step::begin(place, Arc::new(Fixed)).unwrap().held().unwrap().map(|held| held.id)
}

#[test]
fn a_home_that_fell_behind_waits_to_be_asked_out_then_starts_afresh_and_waits_to_be_let_in() {
    let home = ScratchHome::new();
    let device_key = yori_net::key::load(&home.0).unwrap();
    let me = *device_key.public().as_bytes();
    let relay = RelayKey::generate().unwrap().bind(&device_key).to_bytes();
    let place = Place {
        home: home.0.clone(),
        machine: me,
        session: "#1".into(),
        client: ClientId::for_tests(1),
        began: yori_chat::Time::from_unix_millis(0),
    };

    // No chat yet: this home makes one, and asks again with the same
    // one until the machine takes it.
    let Look::Open { public_state: made, .. } = look(&place, &relay, None) else { panic!("no chat made") };
    let Look::Open { public_state: again, .. } = look(&place, &relay, None) else { panic!("not asked again") };
    assert_eq!(made, again);
    let id = held(&place).expect("its state is kept");
    let info = |you| Info {
        id: id.clone(),
        epoch: 0,
        devices: vec![me],
        waiting: vec![],
        held_back: vec![],
        you,
        roles: vec![],
        unread: 0,
    };

    assert!(matches!(look(&place, &relay, Some(&info(ToldStanding::Inside))), Look::Inside));
    // Behind: nothing to do but wait to be asked out.
    let behind = look(&place, &relay, Some(&info(ToldStanding::Behind)));
    assert!(matches!(behind, Look::Stand(Standing::Behind)), "{behind:?}");
    assert_eq!(held(&place), Some(id.clone()), "its state is kept while it is in the chat");
    // Out: its state goes, and it gives key packages and waits.
    let out = look(&place, &relay, Some(&info(ToldStanding::Outside { key_packages: 0 })));
    let Look::Give(packages) = out else { panic!("no key packages given: {out:?}") };
    assert_eq!(packages.len(), 8);
    assert_eq!(held(&place), None, "its state of the chat is deleted");
    let waiting = look(&place, &relay, Some(&info(ToldStanding::Outside { key_packages: 8 })));
    assert!(matches!(waiting, Look::Stand(Standing::Waiting)), "{waiting:?}");
    // Added while away: the machine says it is joining.
    let added = look(&place, &relay, Some(&info(ToldStanding::Joining { epoch: 1 })));
    assert!(matches!(added, Look::Join), "{added:?}");
}

#[test]
fn a_chat_its_machine_cant_have_back_now_is_waited_for_and_nothing_made() {
    let home = ScratchHome::new();
    let device_key = yori_net::key::load(&home.0).unwrap();
    let me = *device_key.public().as_bytes();
    let place = Place {
        home: home.0.clone(),
        machine: me,
        session: "#1".into(),
        client: ClientId::for_tests(1),
        began: yori_chat::Time::from_unix_millis(0),
    };
    // Waiting, the machine names no relay: none is checked or needed.
    for why in [crate::chat::WhyWaits::Unreadable, crate::chat::WhyWaits::RelayKeys] {
        let step = Step::begin(&place, Arc::new(Fixed)).unwrap();
        let look = step.look(&Told { chat: &Now::Waits { why, waited: 5 }, dialed: None }).unwrap();
        drop(step);
        let told = Standing::MachineWaits { why, waited: 5 };
        assert!(matches!(look, Look::Stand(standing) if standing == told), "{look:?}");
    }
    assert_eq!(held(&place), None, "a chat made while one is kept");
}

#[test]
fn a_relay_another_machine_signed_is_refused() {
    let home = ScratchHome::new();
    let me = *yori_net::key::load(&home.0).unwrap().public().as_bytes();
    let other = yori_net::DeviceKey::generate().unwrap();
    let relay = RelayKey::generate().unwrap().bind(&other).to_bytes();
    let place = Place {
        home: home.0.clone(),
        machine: me,
        session: "#1".into(),
        client: ClientId::for_tests(1),
        began: yori_chat::Time::from_unix_millis(0),
    };
    let step = Step::begin(&place, Arc::new(Fixed)).unwrap();
    let none = Now::None { relay: relay.to_vec(), next: [1; 16] };
    assert!(step.look(&Told { chat: &none, dialed: None }).is_err());
    drop(step);
    assert_eq!(held(&place), None, "no chat made for it");
}
