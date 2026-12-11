//! What the caller is told, and in what order, however little it reads.

use super::{MOST_REFUSALS, MOST_REPLACED, Untold};
use crate::chat::End;
use crate::session_chat::events::{
    ChatEvent, ChatFileKind, Entry, Failure, Happened, MessageNumber, Placed, Refused, Replaced,
};
use crate::session_chat::status::{ChatStatus, Standing};
use yori_proto::keeping::{ItemKey, NotUnderstood};

fn status(waiting: u8) -> ChatStatus {
    ChatStatus {
        standing: Standing::Inside,
        devices: vec![[1; 32]],
        waiting: vec![[waiting; 32]],
        held_back: vec![],
        restarted: None,
        roles: vec![],
        unread: 0,
        adding: vec![],
    }
}

fn entry(order: u64) -> Entry {
    let number = MessageNumber { chat: vec![1], sender: [2; 32], counter: order };
    let what = Happened::Message { number, sent_at: order, text: format!("{order}"), terminal: None };
    Entry { placed: Placed::Ordered { order, at: order }, what }
}

/// How many events `untold` holds, an entry each.
fn held(untold: &Untold) -> usize {
    let one = |held: bool| usize::from(held);
    untold.entries.len()
        + one(untold.status.is_some())
        + untold.refused.len()
        + one(untold.more_refused > 0)
        + untold.replaced.len()
        + one(untold.more_replaced.writes > 0)
        + untold.given_up.len()
        + one(untold.up_to_date)
        + one(untold.away)
        + one(!untold.ending.is_told())
}

/// A write's replacement of the later release's item at `key`.
fn replaced(key: u64) -> Replaced {
    let items = vec![NotUnderstood { list: "chat.items".into(), key: ItemKey::Unsigned(key), inside: vec![] }];
    Replaced::Items { file: ChatFileKind::Chats, items }
}

fn told(untold: &mut Untold) -> Vec<ChatEvent> {
    std::iter::from_fn(|| untold.next()).collect()
}

/// A write's replacement of the later release's items at `keys`.
fn replaced_at(keys: std::ops::Range<u64>) -> Replaced {
    let item = |key| NotUnderstood { list: "chat.items".into(), key: ItemKey::Unsigned(key), inside: vec![] };
    Replaced::Items { file: ChatFileKind::State, items: keys.map(item).collect() }
}

/// Past the first few, writes' replacements are folded into one report
/// that says how many items they replaced in all, so a caller can say
/// them in one line, and how many writes; a fold told in adds both.
#[test]
fn a_fold_of_writes_replacements_counts_the_items_they_replaced_and_the_writes() {
    let mut untold = Untold::default();
    for n in 0..u64::try_from(MOST_REPLACED).unwrap() {
        untold.tell(ChatEvent::Replaced(replaced(n)));
    }
    untold.tell(ChatEvent::Replaced(replaced_at(0..3)));
    untold.tell(ChatEvent::Replaced(replaced_at(3..5)));
    untold.tell(ChatEvent::Replaced(Replaced::More { writes: 2, items: 7 }));
    let folded: Vec<_> = told(&mut untold)
        .into_iter()
        .filter(|event| matches!(event, ChatEvent::Replaced(Replaced::More { .. })))
        .collect();
    assert_eq!(folded, [ChatEvent::Replaced(Replaced::More { writes: 4, items: 12 })]);
}

#[test]
fn a_caller_that_never_reads_makes_it_hold_a_few_events_however_much_happens() {
    let mut untold = Untold::default();
    for n in 0..100_000u64 {
        untold.tell(ChatEvent::Status(status(u8::try_from(n % 200).unwrap())));
        untold.tell(ChatEvent::Refused(Refused::Item { order: n, why: "not signed".into() }));
        untold.tell(ChatEvent::Replaced(replaced(n)));
        untold.tell(ChatEvent::AddGivenUp { device: [7; 32] });
        untold.tell(ChatEvent::UpToDate);
        untold.tell(ChatEvent::Away);
        untold.back();
        untold.kept();
    }
    // One of each kind, the refusals and replacements told one by one
    // up to a few.
    assert!(held(&untold) <= MOST_REFUSALS + MOST_REPLACED + 6, "it holds {}", held(&untold));
    let told = told(&mut untold);
    assert_eq!(told.first(), Some(&ChatEvent::Status(status(199))), "the latest status");
    let refused = told.iter().filter(|event| matches!(event, ChatEvent::Refused(Refused::Item { .. }))).count();
    assert_eq!(refused, MOST_REFUSALS);
    let more = u64::try_from(100_000 - MOST_REFUSALS).unwrap();
    assert!(told.contains(&ChatEvent::Refused(Refused::More { count: more })), "{told:?}");
    let replaced = told.iter().filter(|event| matches!(event, ChatEvent::Replaced(Replaced::Items { .. })));
    assert_eq!(replaced.count(), MOST_REPLACED);
    let more = u64::try_from(100_000 - MOST_REPLACED).unwrap();
    assert!(told.contains(&ChatEvent::Replaced(Replaced::More { writes: more, items: more })), "{told:?}");
    assert!(!told.contains(&ChatEvent::Away), "the machine is back: an away nobody read is over");
}

#[test]
fn what_was_kept_is_told_first_and_up_to_date_only_once_the_kept_chat_was_read() {
    let mut untold = Untold::default();
    untold.tell(ChatEvent::UpToDate);
    untold.tell(ChatEvent::Status(status(1)));
    untold.kept();
    assert!(untold.wants_entries());
    untold.read(vec![entry(1), entry(2)], true);
    assert_eq!(untold.next(), Some(ChatEvent::Kept(entry(1))));
    assert_eq!(untold.next(), Some(ChatEvent::Kept(entry(2))));
    assert!(untold.wants_entries(), "the kept chat may hold more: read before anything else is told");
    untold.read(vec![entry(3)], false);
    let rest = told(&mut untold);
    assert_eq!(rest, [ChatEvent::Kept(entry(3)), ChatEvent::Status(status(1)), ChatEvent::UpToDate]);
    assert!(untold.is_empty());
}

#[test]
fn the_end_is_told_last_and_the_machine_away_while_it_is() {
    let mut untold = Untold::default();
    untold.tell(ChatEvent::Away);
    untold.tell(ChatEvent::Ended(End::SessionEnded));
    untold.tell(ChatEvent::AddGivenUp { device: [3; 32] });
    untold.tell(ChatEvent::AddGivenUp { device: [3; 32] });
    let told = told(&mut untold);
    assert_eq!(told, [ChatEvent::AddGivenUp { device: [3; 32] }, ChatEvent::Away, ChatEvent::Ended(End::SessionEnded)]);
}

#[test]
fn a_failure_after_the_end_is_told_after_it_and_never_in_its_place() {
    let mut untold = Untold::default();
    untold.tell(ChatEvent::Ended(End::SessionEnded));
    // Reading the kept chat to tell the rest failed.
    untold.tell(ChatEvent::Failed(Failure::Folder("the disk is gone".into())));
    untold.tell(ChatEvent::Failed(Failure::Folder("and again".into())));
    let told = told(&mut untold);
    assert_eq!(
        told,
        [ChatEvent::Ended(End::SessionEnded), ChatEvent::Failed(Failure::Folder("the disk is gone".into()))]
    );
}

#[test]
fn nothing_follows_a_failure_nor_a_second_end_even_once_the_first_was_told() {
    let disk = |why: &str| ChatEvent::Failed(Failure::Folder(why.into()));
    let mut untold = Untold::default();
    untold.tell(disk("the disk is gone"));
    untold.tell(disk("and again"));
    assert_eq!(told(&mut untold), [disk("the disk is gone")]);
    untold.tell(disk("once more"));
    untold.tell(ChatEvent::Ended(End::SessionEnded));
    assert_eq!(told(&mut untold), []);

    let mut untold = Untold::default();
    untold.tell(ChatEvent::Ended(End::SessionEnded));
    assert_eq!(told(&mut untold), [ChatEvent::Ended(End::SessionEnded)]);
    untold.tell(ChatEvent::Ended(End::SessionEnded));
    untold.tell(disk("reading the rest"));
    assert_eq!(told(&mut untold), [disk("reading the rest")], "a failure after the end, once");
    untold.tell(disk("and again"));
    assert_eq!(told(&mut untold), []);
}
