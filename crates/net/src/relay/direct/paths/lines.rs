//! The connections dialed straight from a place's sockets ([`super`]),
//! by where they go: what each hears.

use super::{Paths, canonical};
use crate::key::PublicKey;
use crate::relay::direct::tag::Tag;
use crate::relay::inbox::{Datagram, Inbox};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Weak};

/// The connections dialed straight to one address, all to one machine.
pub(super) struct Straight {
    peer: PublicKey,
    lines: HashMap<Tag, Line>,
}

/// One connection dialed straight: where it hears.
struct Line {
    inbox: Weak<Inbox>,
}

impl Line {
    fn is_live(&self) -> bool {
        self.inbox.strong_count() > 0
    }
}

impl Straight {
    /// Whether a connection there is still going.
    pub(super) fn is_live(&self) -> bool {
        self.lines.values().any(Line::is_live)
    }

    /// Forget the connections that are over: whether any is left.
    pub(super) fn prune(&mut self) -> bool {
        self.lines.retain(|_, line| line.is_live());
        !self.lines.is_empty()
    }
}

impl Paths {
    /// A connection dialed straight to `to`, at the machine with the key
    /// `peer`: its tag, and where it hears what comes from there for it.
    /// `None` while connections to another machine go there.
    pub(crate) fn straight(&self, to: SocketAddr, peer: PublicKey) -> Option<(Tag, Arc<Inbox>)> {
        let to = canonical(to);
        let mut table = self.table.lock().unwrap();
        table.straight.retain(|_, straight| straight.prune());
        let straight = table.straight.entry(to).or_insert_with(|| Straight { peer, lines: HashMap::new() });
        if straight.peer != peer {
            return None;
        }
        let tag = std::iter::repeat_with(Tag::random).find(|tag| !straight.lines.contains_key(tag))?;
        let inbox = Arc::new(Inbox::default());
        let line = Line { inbox: Arc::downgrade(&inbox) };
        straight.lines.insert(tag, line);
        Some((tag, inbox))
    }

    /// Give `datagram`, from `from`, to the connection dialed straight
    /// there whose tag it carries; or, a short header of none of theirs,
    /// which a stateless reset looks like (its bytes are random), to each
    /// of them, which knows its own.
    pub(crate) fn heard_straight(&self, from: SocketAddr, datagram: &Datagram) {
        let table = self.table.lock().unwrap();
        let Some(straight) = table.straight.get(&canonical(from)) else { return };
        if let Some(line) = Tag::of(&datagram.bytes).and_then(|tag| straight.lines.get(&tag)) {
            if let Some(inbox) = line.inbox.upgrade() {
                inbox.put(datagram.clone());
            }
            return;
        }
        if Tag::is_short_header(&datagram.bytes) {
            straight
                .lines
                .values()
                .filter_map(|line| line.inbox.upgrade())
                .for_each(|inbox| inbox.put(datagram.clone()));
        }
    }
}
