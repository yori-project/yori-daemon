use super::*;
use crate::{Answer, Environment, Standing};
use std::cell::{Cell, RefCell};

/// A step whose files are in memory: `Some` holds what is written in each part,
/// and one that isn't there went with its agent.
#[derive(Default)]
struct Fake {
    files: RefCell<BTreeMap<PartKey, Option<u32>>>,
    broken: RefCell<BTreeSet<PartKey>>,
    writes: Cell<usize>,
}

impl Parts for Fake {
    fn knows(&self, key: &PartKey) -> bool {
        key.part != "from-a-later-release"
    }

    fn look(&self, key: &PartKey) -> Result<Presence, Reason> {
        Ok(match self.files.borrow().get(key) {
            Some(Some(_)) => Presence::Ours,
            Some(None) => Presence::Absent,
            None => Presence::Uninstalled,
        })
    }

    fn write(&self, key: &PartKey, revision: u32) -> Result<(), Reason> {
        if self.broken.borrow().contains(key) {
            return Err(Reason::NotWritable);
        }
        self.writes.set(self.writes.get() + 1);
        self.files.borrow_mut().insert(key.clone(), Some(revision));
        Ok(())
    }

    fn take_out(&self, key: &PartKey) -> Result<(), Reason> {
        if self.broken.borrow().contains(key) {
            return Err(Reason::NotWritable);
        }
        if let Some(there) = self.files.borrow_mut().get_mut(key) {
            *there = None;
        }
        Ok(())
    }
}

impl Fake {
    fn holds(&self, item: &str, part: &str) -> Option<u32> {
        self.files.borrow().get(&key(item, part)).copied().flatten()
    }

    fn deleted_by_hand(&self, item: &str, part: &str) {
        self.files.borrow_mut().insert(key(item, part), None);
    }

    /// Work until nothing is pending, as the daemon does.
    fn work(&self, wanted: &mut Wanted, items: &[Item]) {
        let outcome = reconcile(self, items, wanted, &|| false);
        let change = wanted.change;
        wanted.take_in(outcome, change);
    }
}

fn key(item: &str, part: &str) -> PartKey {
    key_in(item, part, "home")
}

fn key_in(item: &str, part: &str, folder: &str) -> PartKey {
    PartKey { item: item.into(), part: part.into(), file: format!("/{folder}/{item}/{part}").into() }
}

/// An item with `tools` since revision 1 and `hook` since revision 2.
fn agent(id: &str) -> Item {
    let part = |name: &str, since| PartSpec { key: key(id, name), since };
    Item { id: id.into(), name: id.into(), parts: vec![part("tools", 1), part("hook", 2)] }
}

fn answered(answer: Answer, revision: u32) -> Wanted {
    let mut wanted = Wanted::default();
    wanted.answer(answer, revision, Environment::new());
    wanted
}

fn only(item: &str) -> BTreeSet<String> {
    [item.to_string()].into()
}

#[test]
fn nothing_is_touched_until_somebody_agrees() {
    let fake = Fake::default();
    for mut wanted in [Wanted::default(), answered(Answer::NotNow, 2)] {
        fake.work(&mut wanted, &[agent("a")]);
        assert_eq!(fake.writes.get(), 0);
        assert!(!wanted.is_worth_a_look());
    }
}

#[test]
fn a_later_revision_adds_nothing_until_it_is_agreed_to_nor_once_declined() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 1);
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!((fake.holds("a", "tools"), fake.holds("a", "hook")), (Some(1), None));

    // The daemon is now a release whose step is at revision 2.
    assert_eq!(wanted.standing(2, true, false), Standing::NeedsSetup);
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!(fake.holds("a", "hook"), None, "looked at before the answer");

    wanted.answer(Answer::NotNow, 2, Environment::new());
    fake.deleted_by_hand("unrelated", "x");
    let before = fake.writes.get();
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!(fake.holds("a", "hook"), None, "declined");
    assert!(fake.writes.get() > before, "what was agreed to before is still kept up to date");
    assert_eq!(wanted.standing(2, true, false), Standing::SetUp { more: true });

    wanted.answer(Answer::SetUp, 2, Environment::new());
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!((fake.holds("a", "tools"), fake.holds("a", "hook")), (Some(2), Some(2)));
    assert_eq!(wanted.standing(2, true, false), Standing::SetUp { more: false });
}

#[test]
fn a_part_taken_out_by_hand_stays_out_until_set_up_is_asked_for_again() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 2);
    fake.work(&mut wanted, &[agent("a")]);
    fake.deleted_by_hand("a", "hook");
    for _ in 0..2 {
        fake.work(&mut wanted, &[agent("a")]);
        assert_eq!((fake.holds("a", "tools"), fake.holds("a", "hook")), (Some(2), None));
    }
    wanted.answer(Answer::Retry, 2, Environment::new());
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!(fake.holds("a", "hook"), None, "a retry doesn't undo it");
    wanted.answer(Answer::SetUp, 2, Environment::new());
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!(fake.holds("a", "hook"), Some(2));
}

#[test]
fn an_agent_that_was_uninstalled_is_forgotten_but_not_what_was_taken_out_of_it() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 2);
    fake.work(&mut wanted, &[agent("a"), agent("b")]);
    fake.deleted_by_hand("a", "hook");
    fake.work(&mut wanted, &[agent("a"), agent("b")]);
    fake.files.borrow_mut().clear();
    fake.work(&mut wanted, &[]);
    assert_eq!(wanted.parts, [(key("a", "hook"), Written::TakenOut)].into());
    fake.work(&mut wanted, &[agent("a"), agent("b")]);
    assert_eq!((fake.holds("a", "tools"), fake.holds("a", "hook")), (Some(2), None));
    assert_eq!(wanted.untold, only("b"), "back as a new one");
}

#[test]
fn undoing_one_item_leaves_the_others_and_survives_a_retry() {
    let fake = Fake::default();
    let items = [agent("a"), agent("b")];
    let mut wanted = answered(Answer::SetUp, 2);
    fake.work(&mut wanted, &items);
    wanted.answer(Answer::Undo(only("b")), 2, Environment::new());
    assert!(wanted.pending.is_some(), "an interrupted undo is carried on with");

    fake.work(&mut wanted, &items);
    wanted.answer(Answer::Retry, 2, Environment::new());
    fake.work(&mut wanted, &items);
    assert_eq!((fake.holds("a", "tools"), fake.holds("b", "tools")), (Some(2), None));
    assert_eq!(wanted.standing(2, true, false), Standing::SetUp { more: false });
}

#[test]
fn an_item_that_appears_later_is_set_up_and_told_about_once() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 2);
    fake.work(&mut wanted, &[agent("a")]);
    assert!(wanted.untold.is_empty(), "the person asked for this one");
    fake.work(&mut wanted, &[agent("a"), agent("b")]);
    assert_eq!(wanted.untold, only("b"));
    wanted.answer(Answer::Told(only("a")), 2, Environment::new());
    assert_eq!(wanted.untold, only("b"), "only what was shown");
    wanted.answer(Answer::Told(only("b")), 2, Environment::new());
    fake.work(&mut wanted, &[agent("a"), agent("b")]);
    assert!(wanted.untold.is_empty());
}

#[test]
fn removing_takes_out_unrecorded_entries_and_those_in_a_folder_used_before() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 2);
    let mut moved = agent("a");
    fake.work(&mut wanted, &[moved.clone()]);
    for part in &mut moved.parts {
        part.key = key_in("a", &part.key.part, "elsewhere");
    }
    fake.work(&mut wanted, &[moved.clone()]);
    assert!(wanted.untold.is_empty(), "an agent that moved its settings isn't a new one");
    // An earlier release set this one up, and kept no record.
    fake.files.borrow_mut().insert(key("b", "tools"), Some(1));

    wanted.answer(Answer::Remove, 2, Environment::new());
    fake.work(&mut wanted, &[moved, agent("b")]);
    assert!(fake.files.borrow().values().all(Option::is_none), "{:?}", fake.files);
    assert_eq!((wanted.parts.len(), wanted.standing(2, true, false)), (0, Standing::NotNow));
}

#[test]
fn a_part_a_later_release_wrote_is_kept_in_the_record_untouched() {
    let fake = Fake::default();
    let later = key("a", "from-a-later-release");
    fake.files.borrow_mut().insert(later.clone(), Some(3));
    let mut wanted = answered(Answer::SetUp, 3);
    wanted.parts.insert(later.clone(), Written::There);
    for answer in [Answer::SetUp, Answer::Remove] {
        wanted.answer(answer, 2, Environment::new());
        fake.work(&mut wanted, &[agent("a")]);
        assert_eq!(wanted.parts.get(&later), Some(&Written::There));
        assert_eq!(fake.files.borrow()[&later], Some(3));
    }
}

#[test]
fn a_failure_is_told_and_the_rest_is_done_then_a_retry_finishes() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 2);
    fake.broken.borrow_mut().insert(key("a", "tools"));
    fake.work(&mut wanted, &[agent("a"), agent("b")]);
    assert_eq!((fake.holds("a", "hook"), fake.holds("b", "tools")), (Some(2), Some(2)));
    assert_eq!(wanted.standing(2, true, false), Standing::Failed);
    fake.broken.borrow_mut().clear();
    wanted.answer(Answer::Retry, 2, Environment::new());
    fake.work(&mut wanted, &[agent("a"), agent("b")]);
    assert_eq!((fake.holds("a", "tools"), wanted.failures.len()), (Some(2), 0));
}

#[test]
fn a_removal_that_failed_is_told_as_failed_and_tried_again() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 2);
    fake.work(&mut wanted, &[agent("a")]);
    fake.broken.borrow_mut().insert(key("a", "tools"));
    wanted.answer(Answer::Remove, 2, Environment::new());
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!(wanted.standing(2, true, false), Standing::Failed);
    fake.broken.borrow_mut().clear();
    wanted.answer(Answer::Retry, 2, Environment::new());
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!((fake.holds("a", "tools"), wanted.standing(2, true, false)), (None, Standing::NotNow));
}

#[test]
fn an_answer_that_comes_while_working_is_never_lost() {
    let fake = Fake::default();
    let mut wanted = answered(Answer::SetUp, 2);
    let begun = wanted.change;
    let outcome = reconcile(&fake, &[agent("a")], &wanted, &|| false);
    wanted.answer(Answer::Remove, 2, Environment::new());
    wanted.take_in(outcome, begun);
    assert_eq!(wanted.pending, Some(Pending::Remove));
    fake.work(&mut wanted, &[agent("a")]);
    assert_eq!((fake.holds("a", "tools"), fake.holds("a", "hook"), wanted.pending), (None, None, None));
}

#[test]
fn work_told_to_stop_is_still_pending_and_finishes_when_run_again() {
    let mut wanted = answered(Answer::SetUp, 2);
    let items = [agent("a"), agent("b")];
    let fake = Fake::default();
    for stop_after in 0..4 {
        let asked = Cell::new(0);
        let stop = || asked.replace(asked.get() + 1) >= stop_after;
        let outcome = reconcile(&fake, &items, &wanted, &stop);
        assert!(!outcome.finished);
        let change = wanted.change;
        wanted.take_in(outcome, change);
        assert_eq!(wanted.pending, Some(Pending::SetUp), "stopped after {stop_after}");
    }
    fake.work(&mut wanted, &items);
    assert_eq!((fake.holds("b", "hook"), wanted.pending, wanted.untold.len()), (Some(2), None, 0));
}
