//! A home's chat state keeps no past epoch's keys: every step reads the state
//! from its file, and that file opens nothing sealed in an epoch the chat has
//! moved past, so a state taken from the home reads nothing said before it.

use super::Machine;
use crate::chat::Passed;
use crate::session_chat::events::Refused;
use crate::session_chat::work::say::Sealed;
use yori_chat::Text;

#[test]
fn a_chats_state_opens_no_message_of_an_epoch_before_its_own() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let sealed = ben.step(|step| step.seal(Text::new("from the epoch before").unwrap(), None)).unwrap();
    let Sealed::Ciphertext(sealed) = sealed else { panic!("not sealed") };
    let ciphertext = sealed.ciphertext().to_vec();
    let renewal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.commit().unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&renewal);
    let order = machine.order();
    let refused = machine.home.take(order, Passed::ToChat(ciphertext), &machine.chat);
    assert_eq!(refused, Some(Refused::Item { order, why: "this device holds no key that opens it".into() }));
}
