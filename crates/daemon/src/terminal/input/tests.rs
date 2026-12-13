use super::super::{FirstScreen, InHolder, Person, Place, Terminal, Who};
use crate::link::Link;

/// Lead input delivers without waiting on `Terminal.state`, so heavy output
/// (`screen.feed()`) or redraw formatting never stalls a keystroke.
#[test]
fn lead_input_does_not_block_while_screen_state_is_locked() {
    let place = Place { session: 1, session_name: "pair".into(), id: 9, number: 1, name: None };
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: Link::ended(), id: 1 },
        FirstScreen { screen: yori_vt::Screen::new(80, 24).unwrap(), applied: 0, approximate: None },
    );
    let who = Who { name: "alice".into(), fingerprint: None, role: yori_proto::Role::Owner, person: Person::Owner };
    let _joining = t.watch(1, who, Person::Owner, None, 80, 24, None).unwrap();

    // Hold `t.state` to simulate `screen.feed()` or `redraw_within()`.
    let _held = t.state.lock().unwrap();
    // Lead input takes the fast path without touching `t.state`.
    t.input(1, b"a").unwrap();
    assert!(t.lead.lock().unwrap().typed_at.is_some());
}
