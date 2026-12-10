//! The steps of a session's chat with no daemon: homes in scratch
//! folders, the bytes one makes handed to another by the test as the
//! session's machine would pass them, and the machine's facts told by the
//! test. What a client does when a write fails half way, and what it
//! refuses of what a machine passes.

use super::change::Due;
use super::look::{Look, Told};
use super::step::{Place, Step};
use super::take::{Admits, ItemTold, Took};
use crate::SessionId;
use crate::chat::{Info, Item, Passed, Post, Standing as ToldStanding};
use crate::session_chat::events::Refused;
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::folder::clients::ClientId;
use crate::session_chat::folder::kept_chat::kept_reader::KeptReader;
use crate::session_chat::folder::sessions::let_in::{self, LetIn};
use crate::session_chat::outcomes::NotAdded;
use crate::session_chat::scratch::ScratchHome;
use std::path::PathBuf;
use std::sync::Arc;
use yori_chat::{Clock, RelayKey, Time};

const SESSION: &str = "#1";

/// A session's `next`, as a machine would choose it: the test's own.
fn next(of: u8) -> yori_proto::chat_id::Next {
    [of; yori_proto::chat_id::NEXT_LEN]
}

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> Time {
        Time::from_unix_millis(1_800_000_000_000)
    }
}

/// A home, chatting in the session of the machine `machine`.
struct TestHome {
    scratch: ScratchHome,
    place: Place,
}

impl TestHome {
    fn new(machine: [u8; 32]) -> TestHome {
        let scratch = ScratchHome::new();
        let place = Place {
            home: scratch.0.clone(),
            machine,
            session: SESSION.into(),
            client: ClientId::for_tests(1),
            began: yori_chat::Time::from_unix_millis(0),
        };
        TestHome { scratch, place }
    }

    /// What a welcome is joined from here: the machine's own device's,
    /// as a person at this home accepted it (every add in these tests is
    /// the machine's home's).
    fn accepting_the_machine(&self) -> Admits {
        Admits { letter: None, accepted_now: Some(self.place.machine) }
    }

    fn device(&self) -> [u8; 32] {
        *yori_net::key::load(&self.scratch.0).unwrap().public().as_bytes()
    }

    /// One step of this home's, as a client takes one.
    fn step<T>(&self, work: impl FnOnce(&Step<'_>) -> T) -> T {
        self.step_as(self.place.client, work)
    }

    /// One step of this home's, as the client `client` takes one.
    fn step_as<T>(&self, client: ClientId, work: impl FnOnce(&Step<'_>) -> T) -> T {
        let place = Place { client, ..self.place.clone() };
        work(&Step::begin(&place, Arc::new(Fixed)).unwrap())
    }

    fn file(&self, path: &str) -> PathBuf {
        self.scratch.0.join("chat").join(path)
    }

    fn session_folder(&self) -> PathBuf {
        self.file(&format!("machines/{}/{}", hex(&self.place.machine), hex(SESSION.as_bytes())))
    }

    fn key_packages(&self) -> usize {
        std::fs::read_dir(self.file("key-packages")).map_or(0, |entries| entries.count())
    }

    fn holds_state(&self, chat: &[u8]) -> bool {
        self.file(&format!("chats/{}/state", hex(chat))).exists()
    }

    /// What it refused of the item, if it did: given the chat up for it
    /// or not ([`TestHome::took`] says which).
    fn take(&self, order: u64, what: Passed, chat: &[u8]) -> Option<Refused> {
        refused_of(self.took(order, what, chat))
    }

    fn took(&self, order: u64, what: Passed, chat: &[u8]) -> Took {
        let item = Item { order, at: order, what };
        self.step(|step| {
            step.take(
                &item,
                Some(&ItemTold { chat, epoch: 0, you: crate::chat::Standing::Inside, admits: Admits::default() }),
            )
        })
        .unwrap()
    }

    /// Takes `welcome`, the machine saying this home is joining `chat`
    /// with a welcome into `epoch`: what it refused of it, if it did.
    fn join(&self, order: u64, welcome: Vec<u8>, chat: &[u8], epoch: u64) -> Option<Refused> {
        let item = Item { order, at: order, what: Passed::Welcome(welcome) };
        refused_of(
            self.step(|step| {
                step.take(
                    &item,
                    Some(&ItemTold {
                        chat,
                        epoch,
                        you: crate::chat::Standing::Joining { epoch },
                        admits: self.accepting_the_machine(),
                    }),
                )
            })
            .unwrap(),
        )
    }
}

/// The machine: its home made the session's chat, and is in it.
struct Machine {
    home: TestHome,
    relay: Vec<u8>,
    chat: Vec<u8>,
    /// The order of the next item it passes.
    next: u64,
}

impl Machine {
    fn new() -> Machine {
        let mut home = TestHome::new([0; 32]);
        let device_key = yori_net::key::load(&home.scratch.0).unwrap();
        home.place.machine = *device_key.public().as_bytes();
        let relay = RelayKey::generate().unwrap().bind(&device_key).to_bytes().to_vec();
        let look = home
            .step(|step| {
                step.look(&Told { chat: &crate::chat::Now::None { relay: relay.clone(), next: next(1) }, dialed: None })
            })
            .unwrap();
        assert!(matches!(look, Look::Open { .. }));
        let chat = home.step(|step| step.held().unwrap().unwrap().id);
        home.step(|step| step.opened(&chat)).unwrap();
        Machine { home, relay, chat, next: 1 }
    }

    fn info(&self, devices: Vec<[u8; 32]>, waiting: Vec<[u8; 32]>, you: ToldStanding) -> Info {
        Info { id: self.chat.clone(), epoch: 0, devices, waiting, held_back: vec![], you, roles: vec![], unread: 0 }
    }

    /// A home of the session that gave key packages, and waits: them.
    fn newcomer(&self) -> (TestHome, Vec<Vec<u8>>) {
        let home = TestHome::new(self.home.place.machine);
        let info = self.info(vec![self.home.device()], vec![], ToldStanding::Outside { key_packages: 0 });
        let look = home
            .step(|step| {
                step.look(&Told {
                    chat: &crate::chat::Now::Open { relay: self.relay.clone(), info: info.clone() },
                    dialed: None,
                })
            })
            .unwrap();
        let Look::Give(packages) = look else { panic!("no key packages: {look:?}") };
        (home, packages)
    }

    /// The machine's home adds `device` with `package`: the commit, taken
    /// back by it, and the welcome.
    fn add(&mut self, device: [u8; 32], package: Vec<u8>) -> (Passed, Vec<u8>) {
        let begun = self.home.step(|step| step.begin_add(device, Some(package))).unwrap();
        let Ok(Due::Post(Post::Add { commit, welcome })) = begun else { panic!("no add: {begun:?}") };
        self.pass_back(&commit);
        (Passed::ToChat(commit), welcome)
    }

    /// The machine's home takes back what it posted.
    fn pass_back(&mut self, bytes: &[u8]) {
        let order = self.order();
        assert_eq!(self.home.take(order, Passed::ToChat(bytes.to_vec()), &self.chat), None);
    }

    /// The chat's epoch at the machine: as its home took it.
    fn epoch(&self) -> u64 {
        self.home.step(|step| step.held().unwrap().unwrap().chat.epoch())
    }

    fn order(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    /// `newcomer` let in: it waits, the machine's home adds it, and it
    /// joins.
    fn let_in(&mut self) -> TestHome {
        let (newcomer, packages) = self.newcomer();
        let (_, welcome) = self.add(newcomer.device(), packages[0].clone());
        let order = self.order();
        assert_eq!(newcomer.join(order, welcome, &self.chat, self.epoch()), None);
        // Passed nothing: what there is to pass is another test's.
        self.home.step(|step| step.stop_adding()).unwrap();
        newcomer
    }
}

/// What was refused of an item taken, if anything was: a test takes no
/// welcome before it is told the home is joining.
fn refused_of(took: Took) -> Option<Refused> {
    match took {
        Took::Taken | Took::Reported(None) => None,
        Took::Refused(refused) | Took::Reported(Some(refused)) => Some(refused),
        Took::Early => panic!("a welcome taken before the home was told it is joining"),
        Took::Offered { by, .. } => panic!("a welcome from {by:?} offered, not joined"),
    }
}

/// A plain file where a folder is to be made: every write into it fails.
fn block(folder: &std::path::Path) {
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::fs::write(folder, b"in the way").unwrap();
}

#[test]
fn a_join_that_failed_half_way_is_taken_again_with_the_same_key_package() {
    let mut machine = Machine::new();
    let (ben, packages) = machine.newcomer();
    let (_, welcome) = machine.add(ben.device(), packages[0].clone());
    assert_eq!(ben.key_packages(), 8);

    // What it keeps can't be written: the step fails, and nothing of the
    // join is: its key package, its mark that it waits, no state.
    let kept = ben.session_folder().join("kept");
    block(&kept);
    let item = Item { order: 9, at: 9, what: Passed::Welcome(welcome.clone()) };
    let told = ItemTold {
        chat: &machine.chat,
        epoch: machine.epoch(),
        you: crate::chat::Standing::Joining { epoch: machine.epoch() },
        admits: ben.accepting_the_machine(),
    };
    assert!(ben.step(|step| step.take(&item, Some(&told))).is_err());
    assert_eq!(ben.key_packages(), 8, "the key package it would have joined with is kept");
    assert!(ben.session_folder().join("waiting").exists(), "it still waits");
    assert!(!ben.holds_state(&machine.chat));

    // The welcome comes again: joined.
    std::fs::remove_file(&kept).unwrap();
    assert_eq!(ben.join(9, welcome, &machine.chat, machine.epoch()), None);
    assert!(ben.holds_state(&machine.chat));
    assert_eq!(ben.key_packages(), 7, "used, once the state is written");
    assert!(!ben.session_folder().join("waiting").exists());
}

#[test]
fn a_welcome_to_another_chat_or_from_another_relay_is_refused_and_uses_no_key_package() {
    let mut machine = Machine::new();
    let (ben, packages) = machine.newcomer();
    let (_, welcome) = machine.add(ben.device(), packages[0].clone());
    let refused = ben.join(5, welcome, b"another chat", machine.epoch());
    assert_eq!(refused, Some(Refused::WelcomeNotExpected { order: 5 }));
    assert_eq!(ben.key_packages(), 8);

    // A chat another machine relays, which added ben: not this session's.
    let mut elsewhere = Machine::new();
    let (_, welcome) = elsewhere.add(ben.device(), packages[1].clone());
    let refused = ben.join(6, welcome, &elsewhere.chat, elsewhere.epoch());
    assert!(matches!(&refused, Some(Refused::Item { order: 6, why }) if why.contains("relay")), "{refused:?}");
    assert!(!ben.holds_state(&elsewhere.chat));
}

#[test]
fn history_is_taken_from_the_device_that_added_this_home_alone_and_whatever_a_write_left_is_no_piece() {
    let mut machine = Machine::new();
    let cy = machine.let_in();
    let (ben, packages) = machine.newcomer();
    let (commit, welcome) = machine.add(ben.device(), packages[0].clone());
    // Cy takes the commit that added ben, so it can seal to ben too.
    let order = machine.next - 1;
    assert_eq!(cy.take(order, commit, &machine.chat), None);
    let order = machine.order();
    assert_eq!(ben.join(order, welcome, &machine.chat, machine.epoch()), None);

    // A piece cy sealed is refused: cy didn't add ben.
    let from_cy = cy.step(|step| step.seal_history(&step.held().unwrap().unwrap(), &ben.device(), u64::MAX).unwrap());
    let refused = ben.take(order + 10, Passed::History(from_cy[0].clone()), &machine.chat);
    assert!(matches!(&refused, Some(Refused::Item { why, .. }) if why.contains("device")), "{refused:?}");

    // What a dead write left among the pieces, and a piece damaged on
    // disk, are no pieces: the one from the adder makes the history.
    let pieces = ben.file(&format!("chats/{}/pieces", hex(&machine.chat)));
    std::fs::create_dir_all(&pieces).unwrap();
    std::fs::write(pieces.join(".00000000000000000001.77.tmp"), b"half a write").unwrap();
    std::fs::write(pieces.join("00000000000000000002"), b"damaged").unwrap();
    let sealed = machine.home.step(|step| {
        let held = step.held().unwrap().unwrap();
        step.seal_history(&held, &ben.device(), u64::MAX).unwrap()
    });
    assert_eq!(ben.take(order + 20, Passed::History(sealed[0].clone()), &machine.chat), None);
    assert!(!pieces.exists(), "the history is complete, and its pieces gone");
}

#[test]
fn a_home_removed_keeps_its_leaving_before_its_state_goes() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let removal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.remove(&yori_net::PublicKey::from_bytes(ben.device()).unwrap()).unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&removal);
    let order = machine.order() - 1;

    // Its leaving can't be kept: the state stays, so it is taken again.
    let kept = ben.session_folder().join("kept").join(hex(&machine.chat));
    let moved = kept.with_extension("aside");
    std::fs::rename(&kept, &moved).unwrap();
    block(&kept);
    let item = Item { order, at: order, what: Passed::ToChat(removal.clone()) };
    assert!(
        ben.step(|step| step.take(
            &item,
            Some(&ItemTold {
                chat: &machine.chat,
                epoch: 0,
                you: crate::chat::Standing::Inside,
                admits: Admits::default()
            })
        ))
        .is_err()
    );
    assert!(ben.holds_state(&machine.chat), "still there to take the removal again");

    std::fs::remove_file(&kept).unwrap();
    std::fs::rename(&moved, &kept).unwrap();
    assert_eq!(ben.take(order, Passed::ToChat(removal), &machine.chat), None);
    assert!(!ben.holds_state(&machine.chat), "deleted once it is out");
    let left = std::fs::read_dir(&kept).unwrap().count();
    assert_eq!(left, 2, "its join and its leaving are kept");
}

#[test]
fn a_key_package_taken_while_busy_is_kept_and_added_with_later() {
    let mut machine = Machine::new();
    let (ben, ben_packages) = machine.newcomer();
    let (cy, cy_packages) = machine.newcomer();
    let ben_add = machine.home.step(|step| step.begin_add(ben.device(), Some(ben_packages[0].clone()))).unwrap();
    assert!(matches!(ben_add, Ok(Due::Post(Post::Add { .. }))));
    // Busy adding ben: cy's package is kept, not lost.
    let busy = machine.home.step(|step| step.begin_add(cy.device(), Some(cy_packages[0].clone()))).unwrap();
    assert_eq!(busy.err(), Some(NotAdded::Busy));
    let Ok(Due::Post(Post::Add { commit, .. })) = ben_add else { unreachable!() };
    machine.pass_back(&commit);
    machine.home.step(|step| step.stop_adding()).unwrap();
    // Nothing fetched again: the one kept is added with.
    let cy_add = machine.home.step(|step| step.begin_add(cy.device(), None)).unwrap();
    assert!(matches!(cy_add, Ok(Due::Post(Post::Add { .. }))), "{cy_add:?}");
}

#[test]
fn a_device_a_device_took_out_of_the_chat_is_let_in_no_more() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let session = SessionId::new(SESSION);
    let_in::let_in(&machine.home.scratch.0, LetIn::into_session(machine.home.place.machine, &session, ben.device()))
        .unwrap();
    let removal = machine.home.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.remove(&yori_net::PublicKey::from_bytes(ben.device()).unwrap()).unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&removal);
    let waiting = machine.info(vec![machine.home.device()], vec![ben.device()], ToldStanding::Inside);
    let due = machine.home.step(|step| step.due(&waiting, &[])).unwrap();
    assert!(matches!(due, Due::Nothing), "not added again: {due:?}");
}

#[test]
fn what_a_dead_write_left_is_never_read_and_goes_and_a_new_device_key_forgets_what_the_old_held() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let kept = ben.session_folder().join("kept").join(hex(&machine.chat));
    let temp = kept.join(".00000000000000000099.77.tmp");
    std::fs::write(&temp, b"half a write").unwrap();
    let (entries, more) = ben.step(|step| step.kept_next(&mut KeptReader::default(), usize::MAX)).unwrap();
    assert!(!more);
    assert_eq!(entries.len(), 1, "its join alone: {entries:?}");
    let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    let look = ben
        .step(|step| {
            step.look(&Told {
                chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: info.clone() },
                dialed: None,
            })
        })
        .unwrap();
    assert!(matches!(look, Look::Inside));
    assert!(!temp.exists(), "cleared as the client looked");

    // Its device key made anew: nothing the old one held is of use.
    let pieces = ben.file(&format!("chats/{}/pieces", hex(&machine.chat)));
    std::fs::create_dir_all(&pieces).unwrap();
    std::fs::write(pieces.join("00000000000000000005"), b"a piece").unwrap();
    yori_net::key::make_new(&ben.scratch.0).unwrap();
    ben.step(|_| ());
    assert!(!ben.holds_state(&machine.chat) && !pieces.exists());
    assert_eq!(ben.key_packages(), 0);
    assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 1, "what it kept stays");
}

#[test]
fn a_history_pass_cut_off_goes_on_with_the_same_pieces() {
    let mut machine = Machine::new();
    let (ben, packages) = machine.newcomer();
    machine.add(ben.device(), packages[0].clone());
    let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    let Due::Pass { pieces, .. } = machine.home.step(|step| step.due(&info, &[])).unwrap() else { panic!("no pass") };
    // None was posted (the connection ended): the same set is passed.
    machine.home.step(|step| step.passed(0)).unwrap();
    let Due::Pass { pieces: again, .. } = machine.home.step(|step| step.due(&info, &[])).unwrap() else {
        panic!("no pass")
    };
    assert_eq!(again, pieces, "sealed once");
    machine.home.step(|step| step.passed(pieces.len())).unwrap();
    assert!(matches!(machine.home.step(|step| step.due(&info, &[])).unwrap(), Due::Nothing));
}

#[test]
fn a_device_another_device_added_first_is_passed_the_chat_by_that_one_alone() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let (cy, packages) = machine.newcomer();
    let mine = machine.home.step(|step| step.begin_add(cy.device(), Some(packages[0].clone()))).unwrap();
    assert!(matches!(mine, Ok(Due::Post(Post::Add { .. }))), "{mine:?}");
    // Ben's add of cy is ordered first.
    let theirs = ben.step(|step| step.begin_add(cy.device(), Some(packages[1].clone()))).unwrap();
    let Ok(Due::Post(Post::Add { commit, .. })) = theirs else { panic!("ben adds nobody: {theirs:?}") };
    machine.pass_back(&commit);
    assert!(!machine.home.step(|step| step.is_adding(&cy.device())).unwrap(), "this home adds cy no more");
    let info = machine.info(vec![machine.home.device(), ben.device(), cy.device()], vec![], ToldStanding::Inside);
    let due = machine.home.step(|step| step.due(&info, &[])).unwrap();
    assert!(matches!(due, Due::Nothing), "this home passes cy nothing: {due:?}");
}

#[test]
fn an_add_that_can_no_longer_be_made_is_given_up_and_says_so() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let (cy, packages) = machine.newcomer();
    let mine = machine.home.step(|step| step.begin_add(cy.device(), Some(packages[0].clone()))).unwrap();
    assert!(matches!(mine, Ok(Due::Post(Post::Add { .. }))), "{mine:?}");
    // Ben's change is ordered first, and cy waits no more.
    let renewal = ben.step(|step| {
        let mut held = step.held().unwrap().unwrap();
        let change = held.chat.commit().unwrap();
        step.flush().unwrap();
        change.commit
    });
    machine.pass_back(&renewal);
    assert!(machine.home.step(|step| step.is_adding(&cy.device())).unwrap(), "still adding: its add is built again");
    let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    let due = machine.home.step(|step| step.due(&info, &[])).unwrap();
    assert!(matches!(due, Due::GaveUp(device) if device == cy.device()), "{due:?}");
    assert!(!machine.home.step(|step| step.is_adding(&cy.device())).unwrap());
}

mod epochs;
mod given_up;
mod history_once;
mod joining;
mod look;
mod membership;
mod removal;
mod replaced;
mod seal_again;
mod stale;
mod state_format;
mod stillborn;
mod unsent;
