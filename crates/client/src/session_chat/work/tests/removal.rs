//! An owner removes a device, in the steps alone: its
//! own device, one not in the chat, and one while another change waits
//! are refused; a removal whose commit lost its epoch to another's is
//! built again from there while the device is still in, and forgotten
//! once it is out.

use super::{Machine, ToldStanding};
use crate::chat::Post;
use crate::session_chat::outcomes::NotRemoved;
use crate::session_chat::work::change::Due;

#[test]
fn a_removal_whose_commit_lost_its_epoch_is_built_again_and_forgotten_once_the_device_is_out() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    // Cy let in, Ben taking the commit that let it in.
    let (cy, packages) = machine.newcomer();
    let (commit, welcome) = machine.add(cy.device(), packages[0].clone());
    assert_eq!(ben.take(machine.order(), commit, &machine.chat), None);
    let order = machine.order();
    assert_eq!(cy.join(order, welcome, &machine.chat, machine.epoch()), None);
    machine.home.step(|step| step.stop_adding()).unwrap();

    let me = machine.home.device();
    assert_eq!(machine.home.step(|step| step.begin_remove(me)).unwrap(), Err(NotRemoved::Yourself));
    assert_eq!(machine.home.step(|step| step.begin_remove([9; 32])).unwrap(), Err(NotRemoved::NotInChat));
    let Ok(Post::ToChat(first)) = machine.home.step(|step| step.begin_remove(cy.device())).unwrap() else {
        panic!("no removal")
    };
    assert_eq!(machine.home.step(|step| step.begin_remove(ben.device())).unwrap(), Err(NotRemoved::Busy));

    // Ben's commit is ordered first: the removal is built again after it.
    let bens = ben.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.commit().unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&bens);
    let devices = vec![me, ben.device(), cy.device()];
    let info = machine.info(devices, vec![], ToldStanding::Inside);
    let Due::Post(Post::ToChat(again)) = machine.home.step(|step| step.due(&info, &[])).unwrap() else {
        panic!("not built again")
    };
    assert_ne!(again, first, "the commit of an epoch past posted again");
    machine.pass_back(&again);
    assert!(matches!(machine.home.step(|step| step.due(&info, &[])).unwrap(), Due::Nothing));
    let gone = machine.home.step(|step| step.begin_remove(cy.device())).unwrap();
    assert_eq!(gone, Err(NotRemoved::NotInChat), "cy is still in the chat");
    assert!(machine.home.step(|step| step.begin_remove(ben.device())).unwrap().is_ok(), "still busy");
}
