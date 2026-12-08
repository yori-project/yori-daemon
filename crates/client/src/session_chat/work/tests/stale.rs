//! A status older than what this home holds: two clients
//! of one home watch the chat apart, so one may still hold the status it
//! was told before the other joined (outside the chat, a lower epoch).
//! Looking at the chat by it never deletes the state the other joined:
//! only a status of the epoch this home's state is in, or later, says it
//! is out.

use super::Machine;
use crate::chat::Standing as ToldStanding;
use crate::session_chat::work::look::Told;

#[test]
fn a_status_from_before_this_home_joined_never_deletes_what_it_joined() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let joined_in = ben.step(|step| step.held().unwrap().unwrap().chat.epoch());
    let mut before = machine.info(vec![machine.home.device()], vec![], ToldStanding::Outside { key_packages: 8 });
    before.epoch = joined_in - 1;
    let look = |info: &crate::chat::Info| {
        ben.step(|step| {
            step.look(&Told {
                chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: info.clone() },
                dialed: None,
            })
        })
    };
    look(&before).unwrap();
    assert!(ben.step(|step| step.held().unwrap()).is_some(), "the chat it joined is kept");

    // Told it is outside in the epoch it is in (it was removed): it lets go.
    let mut out = before.clone();
    out.epoch = joined_in;
    look(&out).unwrap();
    assert!(ben.step(|step| step.held().unwrap()).is_none(), "out, it starts afresh");
}
