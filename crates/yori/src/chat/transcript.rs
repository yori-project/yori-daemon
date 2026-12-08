//! Which entries `yori chat` prints, and when: held
//! until the chat is up to date, then put in order, then each as it is
//! kept. A message the client crate tells again with the number of one
//! told before (kept as maybe not sent, then as what it became) takes
//! that one's place: while held, it replaces it; once that one was
//! printed, it is printed as taking its place.

use std::collections::HashMap;
use yori_client::session_chat::{Entry, Happened, MessageNumber};

/// What is printed of the chat so far.
pub struct Transcript {
    /// What was kept before it was up to date (`None` since).
    waiting: Option<Vec<Entry>>,
    /// The messages printed as maybe not sent, by number: the only ones
    /// ever told again.
    maybe_printed: HashMap<MessageNumber, Entry>,
}

/// An entry to print now.
#[derive(Debug, PartialEq, Eq)]
pub enum ToPrint {
    /// One not printed before.
    New(Entry),
    /// A message printed before as maybe not sent (`replaces`), as what
    /// it became: in that line's place.
    InPlace { entry: Entry, replaces: Entry },
}

impl Transcript {
    pub fn new() -> Transcript {
        Transcript { waiting: Some(Vec::new()), maybe_printed: HashMap::new() }
    }

    /// Whether it is up to date: entries are printed as they come.
    pub fn is_up_to_date(&self) -> bool {
        self.waiting.is_none()
    }

    /// `entry` was kept: what to print of it now.
    pub fn kept(&mut self, entry: Entry) -> Option<ToPrint> {
        let Some(waiting) = &mut self.waiting else { return Some(self.printed(entry)) };
        let earlier =
            waiting.iter_mut().find(|held| held.number().is_some_and(|number| entry.number() == Some(number)));
        match earlier {
            Some(earlier) => *earlier = entry,
            None => waiting.push(entry),
        }
        None
    }

    /// The chat is up to date: what was held, in order, to print now.
    pub fn up_to_date(&mut self) -> Vec<ToPrint> {
        let Some(mut waiting) = self.waiting.take() else { return Vec::new() };
        yori_client::session_chat::in_order(&mut waiting);
        waiting.into_iter().map(|entry| self.printed(entry)).collect()
    }

    /// `entry`, printed now: in the place of the same message printed as
    /// maybe not sent, if it was.
    fn printed(&mut self, entry: Entry) -> ToPrint {
        let replaces = entry.number().and_then(|number| self.maybe_printed.remove(number));
        if let Happened::MaybeNotSent { number, .. } = &entry.what {
            self.maybe_printed.insert(number.clone(), entry.clone());
        }
        match replaces {
            Some(replaces) => ToPrint::InPlace { entry, replaces },
            None => ToPrint::New(entry),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ToPrint, Transcript};
    use yori_client::session_chat::{Entry, Happened, MessageNumber, Placed};

    fn number(counter: u64) -> MessageNumber {
        MessageNumber { chat: vec![1; 16], sender: [2; 32], counter }
    }

    fn maybe_not_sent(counter: u64) -> Entry {
        let what = Happened::MaybeNotSent { number: number(counter), sent_at: 5, text: "hi".into(), terminal: None };
        Entry { placed: Placed::NotOrdered { after: 3 }, what }
    }

    fn sent(counter: u64, order: u64) -> Entry {
        let what = Happened::Message { number: number(counter), sent_at: 5, text: "hi".into(), terminal: None };
        Entry { placed: Placed::Ordered { order, at: 9 }, what }
    }

    #[test]
    fn a_message_told_again_as_what_it_became_takes_the_place_of_the_first_while_held() {
        let mut transcript = Transcript::new();
        assert_eq!(transcript.kept(maybe_not_sent(1)), None);
        assert_eq!(transcript.kept(sent(2, 4)), None);
        assert_eq!(transcript.kept(sent(1, 7)), None);
        assert_eq!(transcript.up_to_date(), [ToPrint::New(sent(2, 4)), ToPrint::New(sent(1, 7))]);
    }

    #[test]
    fn a_message_told_again_once_printed_is_printed_in_the_place_of_the_first() {
        let mut transcript = Transcript::new();
        assert_eq!(transcript.up_to_date(), []);
        assert_eq!(transcript.kept(maybe_not_sent(1)), Some(ToPrint::New(maybe_not_sent(1))));
        assert_eq!(transcript.kept(sent(2, 4)), Some(ToPrint::New(sent(2, 4))));
        let in_place = ToPrint::InPlace { entry: sent(1, 7), replaces: maybe_not_sent(1) };
        assert_eq!(transcript.kept(sent(1, 7)), Some(in_place));
    }
}
