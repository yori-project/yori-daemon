//! How many devices wait to be let into a chat at once: 64, each with its key
//! packages kept. One more is refused as a value of its own until one of them
//! is let in or goes; one already waiting gives key packages again, not counted
//! twice; a device in the chat that keeps some for later counts as one waiting,
//! so its removal never takes the chat past 64.

use super::room::{Device, Machine, ROOMY, SESSION};
use crate::chat_relay::Bounds;
use bytes::Bytes;
use yori_proto::{ChatDevice, ChatRefusal};

fn with_a_role(machine: &Machine, n: usize) -> ChatDevice {
    let device = [&[0xaa; 24][..], &n.to_be_bytes()].concat().try_into().unwrap();
    machine.give_role(device, false);
    device
}

fn give(machine: &Machine, device: ChatDevice) -> Result<(), ChatRefusal> {
    machine.relays.give_key_packages(SESSION, device, vec![Bytes::from_static(b"a key package")]).unwrap()
}

#[test]
fn a_chat_has_64_devices_waiting_at_most_and_one_more_waits_once_one_is_let_in() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let most = Bounds::REAL.waiting;
    assert_eq!((most, ROOMY.waiting), (64, 64));
    let waiting: Vec<ChatDevice> = (0..most).map(|n| with_a_role(&machine, n)).collect();
    for device in &waiting {
        assert_eq!(give(&machine, *device), Ok(()));
    }
    let late = with_a_role(&machine, most);
    assert_eq!(give(&machine, late), Err(ChatRefusal::TooManyWaiting { most: 64 }));
    // One already waiting gives again; a device in the chat would wait
    // once out of it.
    assert_eq!(give(&machine, waiting[0]), Ok(()));
    assert_eq!(give(&machine, ana.key), Err(ChatRefusal::TooManyWaiting { most: 64 }));
    assert_eq!(machine.look(SESSION, &ana.key).status.open().cloned().unwrap().waiting.len(), 64);

    // One goes (its role taken away): room for one more, which waits.
    machine.take_role(&waiting[1]);
    machine.relays.tend();
    let mut newcomer = Device::new(&machine, false);
    assert_eq!(give(&machine, newcomer.key), Ok(()));
    assert_eq!(give(&machine, late), Err(ChatRefusal::TooManyWaiting { most: 64 }));
    // It is let in: room for the next.
    ana.let_in(&machine, SESSION, &mut newcomer);
    assert_eq!(give(&machine, late), Ok(()));
}

#[test]
fn a_device_in_the_chat_keeping_key_packages_counts_so_its_removal_never_takes_the_chat_past_64() {
    let machine = Machine::new(ROOMY);
    let mut ana = Device::opening(&machine, SESSION);
    let mut ben = Device::new(&machine, false);
    ana.let_in(&machine, SESSION, &mut ben);
    // Ben, in the chat, keeps key packages for later; 63 others wait.
    assert_eq!(give(&machine, ben.key), Ok(()));
    for n in 0..Bounds::REAL.waiting - 1 {
        assert_eq!(give(&machine, with_a_role(&machine, n)), Ok(()));
    }
    let late = with_a_role(&machine, Bounds::REAL.waiting);
    assert_eq!(give(&machine, late), Err(ChatRefusal::TooManyWaiting { most: 64 }));
    // An owner's device takes Ben out: 64 wait, never 65.
    ana.take_all(&machine, SESSION);
    let remove = ana.removing(&ben.key);
    ana.post(&machine, SESSION, remove).unwrap();
    let waiting = machine.look(SESSION, &ana.key).status.open().cloned().unwrap().waiting.len();
    assert!(waiting <= 64, "{waiting} devices wait");
}
