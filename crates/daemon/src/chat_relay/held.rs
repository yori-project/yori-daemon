//! What a chat relay holds for the devices of one chat:
//! every item it took, in order, until each device it is for has said it
//! took it, and how far each device has got. Deciding only: nothing here
//! reads a clock or a file.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use yori_proto::{ChatDevice, ChatPassed};

/// One item held: bytes devices made, which the relay can't open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Held {
    /// Where it comes among everything taken for its chat.
    pub order: u64,
    /// When it was taken, in milliseconds since 1970.
    pub at: u64,
    /// The device that posted it; none for the relay's own requests.
    pub from: Option<ChatDevice>,
    pub to: To,
    pub what: ChatPassed,
}

/// Who an item is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum To {
    /// Every device in the chat when it was taken.
    Everyone,
    /// One device alone: its welcome, a piece of history.
    Device(ChatDevice),
}

impl Held {
    fn bytes(&self) -> usize {
        match &self.what {
            ChatPassed::ToChat(bytes) | ChatPassed::Welcome(bytes) | ChatPassed::History(bytes) => bytes.len(),
        }
    }
}

/// How far one device has got with what is held for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Follower {
    /// It has taken every item for it up to this order: those after are
    /// owed to it.
    taken: u64,
    /// The order of the commit that removed it from the chat: the last
    /// item it is owed.
    until: Option<u64>,
    /// It was let in again by the commit at this order before it took the
    /// one that removed it: once it has, it is owed what comes after this.
    again_from: Option<u64>,
    /// Something it was owed went before it took it: it is owed nothing
    /// more.
    behind: bool,
}

/// How much one watch is sent beyond what its device has taken.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Window {
    pub items: usize,
    pub bytes: usize,
}

/// The items held for one chat and the devices they are held for.
#[derive(Debug, Default, Clone)]
pub(super) struct Holding {
    items: VecDeque<Held>,
    bytes: usize,
    followers: BTreeMap<ChatDevice, Follower>,
}

impl Holding {
    /// What was kept of a holding: its items, oldest first, and followers.
    pub fn restored(mut items: Vec<Held>, followers: Vec<(ChatDevice, Follower)>) -> Holding {
        items.sort_by_key(|item| item.order);
        let bytes = items.iter().map(Held::bytes).sum();
        Holding { items: items.into(), bytes, followers: followers.into_iter().collect() }
    }

    pub fn followers(&self) -> Vec<(ChatDevice, Follower)> {
        self.followers.iter().map(|(device, follower)| (*device, *follower)).collect()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The orders of the items held, oldest first.
    #[cfg(test)]
    pub fn orders(&self) -> Vec<u64> {
        self.items.iter().map(|item| item.order).collect()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// When the oldest item held was taken.
    pub fn oldest_at(&self) -> Option<u64> {
        self.items.front().map(|item| item.at)
    }

    pub fn item(&self, order: u64) -> Option<&Held> {
        self.items.iter().find(|item| item.order == order)
    }

    /// Hold `item`, the newest.
    pub fn hold(&mut self, item: Held) {
        self.bytes += item.bytes();
        self.items.push_back(item);
    }

    /// `device` is owed what is taken for it after `order`: it was let
    /// in by the commit there. One that hasn't yet taken the commit that
    /// removed it is still owed up to that one first.
    pub fn follow(&mut self, device: ChatDevice, order: u64) {
        match self.followers.get_mut(&device) {
            Some(leaving) if leaving.until.is_some() && !leaving.behind => leaving.again_from = Some(order),
            _ => drop(self.followers.insert(device, Follower::from(order))),
        }
    }

    /// `device` is in the chat with nothing known of how far it got: it is
    /// behind.
    pub fn follow_behind(&mut self, device: ChatDevice, order: u64) {
        self.followers.insert(device, Follower { behind: true, ..Follower::from(order) });
    }

    /// `device` can't follow the chat from here: it is owed nothing more,
    /// how far it got kept as it was; one not followed is so from `order`.
    pub fn mark_behind(&mut self, device: &ChatDevice, order: u64) {
        match self.followers.get_mut(device) {
            Some(follower) => follower.behind = true,
            None => self.follow_behind(*device, order),
        }
    }

    /// Nothing is held for `device` any more.
    pub fn unfollow(&mut self, device: &ChatDevice) {
        self.followers.remove(device);
    }

    /// The commit at `order` removed `device`: it is the last item it is owed.
    pub fn leaves_at(&mut self, device: &ChatDevice, order: u64) {
        match self.followers.get_mut(device) {
            // Removed, let in again and removed again before it took any
            // of it: it is out, and owed only its first removal.
            Some(follower) if follower.again_from.is_some() => follower.again_from = None,
            Some(follower) => follower.until = Some(order),
            None => {}
        }
    }

    pub fn follows(&self, device: &ChatDevice) -> bool {
        self.followers.contains_key(device)
    }

    /// Whether `device` is owed its welcome still: one held for it alone
    /// that it hasn't taken.
    pub fn owes_welcome(&self, device: &ChatDevice) -> bool {
        let Some(follower) = self.followers.get(device) else { return false };
        self.items.iter().any(|item| {
            matches!(item.what, ChatPassed::Welcome(_))
                && item.to == To::Device(*device)
                && owes(follower, device, item)
        })
    }

    /// Whether `device` is followed and behind.
    pub fn is_behind(&self, device: &ChatDevice) -> bool {
        self.followers.get(device).is_some_and(|follower| follower.behind)
    }

    /// `device` took every item for it up to `through`. One that has taken
    /// the commit that removed it is followed no longer.
    pub fn taken(&mut self, device: &ChatDevice, through: u64) {
        let newest = self.items.back().map_or(0, |item| item.order);
        let Some(follower) = self.followers.get_mut(device) else { return };
        follower.taken = follower.taken.max(through.min(newest));
        if follower.until.is_none_or(|until| follower.taken < until) {
            return;
        }
        match follower.again_from {
            Some(let_in) => *follower = Follower::from(follower.taken.max(let_in)),
            None => drop(self.followers.remove(device)),
        }
    }

    /// The bytes held that `device` posted.
    pub fn bytes_from(&self, device: &ChatDevice) -> usize {
        self.items.iter().filter(|item| item.from == Some(*device)).map(Held::bytes).sum()
    }

    /// The items `device` is owed that come after `after`, oldest first:
    /// only those within `window` of what it has taken.
    pub fn owed(&self, device: &ChatDevice, after: u64, window: Window) -> Vec<Held> {
        let Some(follower) = self.followers.get(device) else { return Vec::new() };
        let mut bytes = 0;
        let mut within = Vec::new();
        for item in self.items.iter().filter(|item| owes(follower, device, item)) {
            bytes += item.bytes();
            // The first always fits: one item over the window still goes.
            if within.len() >= window.items || (bytes > window.bytes && !within.is_empty()) {
                break;
            }
            within.push(item);
        }
        within.into_iter().filter(|item| item.order > after).cloned().collect()
    }

    /// The order of the newest item `device` is owed and hasn't taken (0
    /// for none): a watch says it as it begins, so its client knows when
    /// it has taken everything that waited for it.
    pub fn newest_owed(&self, device: &ChatDevice) -> u64 {
        let Some(follower) = self.followers.get(device) else { return 0 };
        self.items.iter().rev().find(|item| owes(follower, device, item)).map_or(0, |item| item.order)
    }

    /// Let go of every item no device is owed: their orders.
    pub fn trim(&mut self) -> Vec<u64> {
        let followers = &self.followers;
        let owed = |item: &Held| followers.iter().any(|(device, follower)| owes(follower, device, item));
        let gone: Vec<u64> = self.items.iter().filter(|item| !owed(item)).map(|item| item.order).collect();
        self.items.retain(|item| owed(item));
        self.bytes = self.items.iter().map(Held::bytes).sum();
        gone
    }

    /// Let go of the oldest item, whoever is owed it: they are behind from
    /// now on. Its order.
    pub fn drop_oldest(&mut self) -> Option<u64> {
        let item = self.items.pop_front()?;
        self.bytes -= item.bytes();
        for (device, follower) in &mut self.followers {
            if owes(follower, device, &item) {
                follower.behind = true;
            }
        }
        Some(item.order)
    }

    /// The item at `order` is lost, and with it who it was for: every
    /// device that may have been owed it is behind.
    pub fn lost(&mut self, order: u64) {
        for follower in self.followers.values_mut() {
            if follower.taken < order && follower.until.is_none_or(|until| until >= order) {
                follower.behind = true;
            }
        }
    }
}

/// Whether `device`, as far as `follower` says it got, is owed `item`.
fn owes(follower: &Follower, device: &ChatDevice, item: &Held) -> bool {
    let for_it = match item.to {
        To::Everyone => true,
        To::Device(to) => to == *device,
    };
    let before_it_left = follower.until.is_none_or(|until| item.order <= until);
    let since_let_in_again = follower.again_from.is_some_and(|let_in| item.order > let_in);
    for_it && !follower.behind && item.order > follower.taken && (before_it_left || since_let_in_again)
}

impl Follower {
    /// Owed what comes after `order`.
    fn from(order: u64) -> Follower {
        Follower { taken: order, until: None, again_from: None, behind: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    const ANA: ChatDevice = [1; 32];
    const BEN: ChatDevice = [2; 32];
    const WIDE: Window = Window { items: 64, bytes: 1 << 20 };

    fn item(order: u64, to: To) -> Held {
        Held { order, at: order * 10, from: Some(ANA), to, what: ChatPassed::ToChat(Bytes::from(vec![0; 100])) }
    }

    fn orders(items: &[Held]) -> Vec<u64> {
        items.iter().map(|item| item.order).collect()
    }

    fn two_following() -> Holding {
        let mut holding = Holding::default();
        holding.follow(ANA, 0);
        holding.follow(BEN, 0);
        holding
    }

    #[test]
    fn an_item_is_held_until_every_device_it_is_for_took_it() {
        let mut holding = two_following();
        holding.hold(item(1, To::Everyone));
        holding.hold(item(2, To::Device(BEN)));
        holding.hold(item(3, To::Everyone));
        assert_eq!(orders(&holding.owed(&ANA, 0, WIDE)), [1, 3]);
        assert_eq!(orders(&holding.owed(&BEN, 0, WIDE)), [1, 2, 3]);

        holding.taken(&ANA, 3);
        assert_eq!(holding.trim(), [] as [u64; 0], "ben is still owed all three");
        holding.taken(&BEN, 2);
        assert_eq!(holding.trim(), [1, 2]);
        assert_eq!(orders(&holding.owed(&BEN, 0, WIDE)), [3]);
        assert_eq!(holding.bytes(), 100);
        // More than there is, is all there is; less than before changes nothing.
        holding.taken(&BEN, 99);
        holding.taken(&BEN, 1);
        assert_eq!(holding.trim(), [3]);
        assert_eq!((holding.len(), holding.bytes()), (0, 0));
    }

    #[test]
    fn a_watch_is_sent_only_a_window_past_what_was_taken_and_never_twice() {
        let mut holding = two_following();
        for order in 1..=5 {
            holding.hold(item(order, To::Everyone));
        }
        let narrow = Window { items: 2, bytes: 1 << 20 };
        assert_eq!(orders(&holding.owed(&ANA, 0, narrow)), [1, 2]);
        assert_eq!(orders(&holding.owed(&ANA, 2, narrow)), [] as [u64; 0], "sent already, not yet taken");
        holding.taken(&ANA, 1);
        assert_eq!(orders(&holding.owed(&ANA, 2, narrow)), [3]);
        // By bytes too, and one item over the window still goes.
        let small = Window { items: 64, bytes: 150 };
        assert_eq!(orders(&holding.owed(&BEN, 0, small)), [1]);
        assert_eq!(orders(&holding.owed(&BEN, 0, Window { items: 64, bytes: 1 })), [1]);
    }

    #[test]
    fn a_device_removed_is_owed_the_commit_that_removed_it_and_nothing_after() {
        let mut holding = two_following();
        holding.hold(item(1, To::Everyone));
        holding.hold(item(2, To::Everyone));
        holding.leaves_at(&BEN, 2);
        holding.hold(item(3, To::Everyone));
        assert_eq!(orders(&holding.owed(&BEN, 0, WIDE)), [1, 2]);
        holding.taken(&BEN, 2);
        assert!(!holding.follows(&BEN), "it took its removal: nothing is held for it");
        holding.taken(&ANA, 3);
        assert_eq!(holding.trim(), [1, 2, 3]);
    }

    #[test]
    fn a_device_let_in_again_is_still_owed_its_removal_first_then_what_came_after_it_was_let_in() {
        let mut holding = two_following();
        holding.hold(item(1, To::Everyone));
        holding.leaves_at(&BEN, 1);
        holding.hold(item(2, To::Everyone));
        // Let in again by the commit at 3, with its welcome at 4.
        holding.hold(item(3, To::Everyone));
        holding.follow(BEN, 3);
        holding.hold(item(4, To::Device(BEN)));
        holding.hold(item(5, To::Everyone));
        assert_eq!(orders(&holding.owed(&BEN, 0, WIDE)), [1, 4, 5], "never what was sent while it was out");
        holding.taken(&BEN, 1);
        assert_eq!(orders(&holding.owed(&BEN, 0, WIDE)), [4, 5]);
        assert!(holding.follows(&BEN));
        assert_eq!(holding.bytes_from(&ANA), 500);
    }

    #[test]
    fn a_device_whose_item_went_untaken_is_behind_and_owed_nothing_more() {
        let mut holding = two_following();
        holding.hold(item(1, To::Everyone));
        holding.hold(item(2, To::Everyone));
        holding.taken(&ANA, 1);
        assert_eq!(holding.drop_oldest(), Some(1));
        assert!(holding.is_behind(&BEN) && !holding.is_behind(&ANA));
        assert_eq!(orders(&holding.owed(&BEN, 0, WIDE)), [] as [u64; 0]);
        assert_eq!(orders(&holding.owed(&ANA, 0, WIDE)), [2]);
        // What only a device that is behind was owed is let go of.
        holding.taken(&ANA, 2);
        assert_eq!(holding.trim(), [2]);
    }

    #[test]
    fn what_was_kept_comes_back_in_order_with_how_far_each_device_got() {
        let mut holding = two_following();
        holding.hold(item(1, To::Everyone));
        holding.hold(item(2, To::Device(ANA)));
        holding.taken(&BEN, 1);
        let kept = vec![item(2, To::Device(ANA)), item(1, To::Everyone)];
        let back = Holding::restored(kept, holding.followers());
        assert_eq!(orders(&back.owed(&ANA, 0, WIDE)), [1, 2]);
        assert_eq!(orders(&back.owed(&BEN, 0, WIDE)), [] as [u64; 0]);
        assert_eq!((back.bytes(), back.oldest_at()), (200, Some(10)));
    }
}
