//! The order a session's chat is shown in: one rule
//! for `yori chat` and the app. Entries may come a little before one
//! placed ahead of them ([`super::ChatEvent::Kept`]); this puts them in
//! place.

use super::events::{Entry, Happened, Placed};

/// Puts `entries`, as told, in the order they are shown: chat by chat as
/// they came (each chat after the first begins with its restart line, by
/// this home's own record), and in each the chat from before this home
/// joined first, as it was passed on (a hole in it right after the
/// message before the hole, as told), then by the machine's order, a
/// message never sent right after the change that put it out of reach.
/// The line saying older chats were let go stays first. A sort that keeps
/// the order entries came in where the rule doesn't tell them apart.
pub fn in_order(entries: &mut [Entry]) {
    let starts_a_chat = |entry: &Entry| matches!(entry.what, Happened::Restarted { .. });
    let mut rest = entries;
    while !rest.is_empty() {
        let end = rest.iter().skip(1).position(starts_a_chat).map_or(rest.len(), |at| at + 1);
        let (chat, after) = rest.split_at_mut(end);
        chat.sort_by_key(place);
        rest = after;
    }
}

/// Where `entry` sorts within its chat.
fn place(entry: &Entry) -> (u8, u64) {
    match (&entry.what, entry.placed) {
        (Happened::Restarted { .. } | Happened::OlderChatsLetGo { .. }, _) => (0, 0),
        // The history, holes and all, as it was passed on.
        (_, Placed::PassedOn { .. }) => (1, 0),
        (_, Placed::Ordered { order, .. }) => (1, order),
        // Right after the change that put it out of reach (it came after
        // that change).
        (_, Placed::NotOrdered { after }) => (1, after),
    }
}

#[cfg(test)]
mod tests {
    use super::in_order;
    use crate::session_chat::events::{Entry, Happened, MessageNumber, Placed};
    use crate::session_chat::status::LetInBy;

    const BO: [u8; 32] = [2; 32];

    fn said(counter: u64, placed: Placed) -> Entry {
        let number = MessageNumber { chat: vec![1], sender: BO, counter };
        Entry { placed, what: Happened::Message { number, sent_at: 0, text: format!("{counter}"), terminal: None } }
    }

    fn at(order: u64) -> Entry {
        said(order, Placed::Ordered { order, at: 0 })
    }

    fn texts(entries: &[Entry]) -> Vec<String> {
        let text = |entry: &Entry| match &entry.what {
            Happened::Message { text, .. } | Happened::NotSent { text, .. } => text.clone(),
            Happened::NotPassedOn { missing, .. } => format!("-{missing}"),
            Happened::Restarted { .. } => "restart".into(),
            Happened::OlderChatsLetGo { .. } => "let go".into(),
            _ => unreachable!(),
        };
        entries.iter().map(text).collect()
    }

    #[test]
    fn chats_follow_one_another_and_each_is_by_the_machines_order() {
        let restart = Entry {
            placed: Placed::Ordered { order: 1, at: 1 },
            what: Happened::Restarted { let_in_by: LetInBy::ThisHome },
        };
        let let_go =
            Entry { placed: Placed::Ordered { order: 7, at: 1 }, what: Happened::OlderChatsLetGo { count: 2 } };
        let mut entries = vec![at(9), let_go, at(5), restart, at(2), at(1)];
        in_order(&mut entries);
        assert_eq!(texts(&entries), ["let go", "5", "9", "restart", "1", "2"]);
    }

    #[test]
    fn the_history_comes_first_as_passed_on_its_holes_where_told_and_a_message_never_sent_after_its_change() {
        let passed = Placed::PassedOn { by: BO };
        let hole = Entry { placed: passed, what: Happened::NotPassedOn { sender: BO, missing: 2 } };
        let number = MessageNumber { chat: vec![1], sender: BO, counter: 40 };
        let not_sent = Happened::NotSent { number, sent_at: 0, text: "lost".into(), terminal: None };
        let not_sent = Entry { placed: Placed::NotOrdered { after: 7 }, what: not_sent };
        let mut entries = vec![at(8), said(1, passed), hole, said(4, passed), not_sent, at(3)];
        in_order(&mut entries);
        assert_eq!(texts(&entries), ["1", "-2", "4", "3", "lost", "8"]);
    }
}
