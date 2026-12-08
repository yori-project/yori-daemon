use super::*;

const WHERE: ([u8; 4], u16) = ([192, 0, 2, 9], 4100);

fn to() -> PublicKey {
    yori_net::DeviceKey::generate().unwrap().public()
}

/// A dial asked for with `ask` on the connection of take-over `sent_on`:
/// what its asker hears.
fn asking(dials: &mut Dials, ask: u32, sent_on: u32) -> oneshot::Receiver<Result<DialId, DialRefused>> {
    let (answer, answered) = oneshot::channel();
    dials.dial(ask, to(), answer, sent_on);
    answered
}

#[test]
fn a_dial_known_here_that_the_place_has_no_more_ended_while_this_end_was_away() {
    let mut dials = Dials::default();
    let mut answered = asking(&mut dials, 1, 0);
    assert!(dials.dialed(1, DialId(5)));
    assert_eq!(answered.try_recv(), Ok(Ok(DialId(5))));
    dials.arrived(DialId(6));
    let still = PlaceDial::Arrived { dial: DialId(6), address: WHERE.into(), open: true };
    assert_eq!(dials.square(false, &[still], 1), Squared { ended: vec![DialId(5)], ..Squared::default() });
    // Said once only.
    assert_eq!(dials.square(false, &[still], 2), Squared::default());
}

#[test]
fn a_dial_asked_for_is_answered_from_the_place_or_left_for_its_answer_to_come() {
    let mut dials = Dials::default();
    let mut open = asking(&mut dials, 1, 0);
    let mut unopened = asking(&mut dials, 2, 0);
    let place = [
        PlaceDial::Asked { ask: 1, dial: DialId(7), open: true },
        PlaceDial::Asked { ask: 2, dial: DialId(8), open: false },
    ];
    assert_eq!(dials.square(false, &place, 1), Squared::default());
    assert_eq!(open.try_recv(), Ok(Ok(DialId(7))));
    assert!(unopened.try_recv().is_err(), "answered before its answer came");
    // Its answer comes to the connection now.
    assert!(dials.dialed(2, DialId(8)));
    assert_eq!(unopened.try_recv(), Ok(Ok(DialId(8))));
}

#[test]
fn a_dial_asked_on_an_earlier_connection_that_the_place_never_had_is_asked_again_once() {
    let mut dials = Dials::default();
    let _earlier = asking(&mut dials, 3, 0);
    let _now = asking(&mut dials, 4, 1);
    let squared = dials.square(false, &[], 1);
    assert!(matches!(squared.say[..], [ToRelay::Dial { ask: 3, .. }]), "{squared:?}");
    assert!(dials.square(false, &[], 1).say.is_empty(), "asked again twice");
}

#[test]
fn a_dial_the_place_has_that_nobody_here_wants_is_let_go_of() {
    let mut dials = Dials::default();
    let given_up = asking(&mut dials, 1, 0);
    drop(given_up);
    let place = [
        PlaceDial::Asked { ask: 1, dial: DialId(2), open: true },
        PlaceDial::Asked { ask: 9, dial: DialId(3), open: false },
        PlaceDial::Arrived { dial: DialId(4), address: WHERE.into(), open: true },
    ];
    let squared = dials.square(false, &place, 1);
    let say = [ToRelay::HangUp { dial: DialId(2) }, ToRelay::Cancel { ask: 9 }, ToRelay::HangUp { dial: DialId(4) }];
    assert_eq!(squared, Squared { say: say.to_vec(), ..Squared::default() });
}

#[test]
fn a_dial_made_to_the_place_that_the_holder_never_heard_of_is_told_and_accepted_and_one_accepted_is_again() {
    let mut dials = Dials::default();
    dials.arrived(DialId(1));
    let place = [
        PlaceDial::Arrived { dial: DialId(1), address: WHERE.into(), open: false },
        PlaceDial::Arrived { dial: DialId(2), address: WHERE.into(), open: false },
    ];
    let squared = dials.square(false, &place, 1);
    let say = vec![ToRelay::Accept { dial: DialId(1) }, ToRelay::Accept { dial: DialId(2) }];
    assert_eq!(squared, Squared { arrived: vec![(DialId(2), WHERE.into())], say, ..Squared::default() });
}

#[test]
fn a_listen_asked_on_an_earlier_connection_is_answered_if_the_place_listens_and_asked_again_if_not() {
    let mut dials = Dials::default();
    let (answer, mut answered) = oneshot::channel();
    dials.listen(answer, 0);
    assert!(dials.square(true, &[], 1).say.is_empty());
    assert_eq!(answered.try_recv(), Ok(Ok(())));

    let (answer, mut answered) = oneshot::channel();
    dials.listen(answer, 1);
    assert_eq!(dials.square(false, &[], 2).say, [ToRelay::Listen]);
    dials.listened(Err(ListenRefused::AlreadyListening));
    assert_eq!(answered.try_recv(), Ok(Err(ListenRefused::AlreadyListening)));
}
