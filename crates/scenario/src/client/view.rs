//! Everything the daemon has shown one client, kept current by its reader
//! task, and what a waiter reads of it.

use super::replies::{InviteView, Reply, Transfer};
use super::subscription::Subscription;
use super::term_view::TermView;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use yori_proto::{self as proto, ServerMsg};

/// Everything the daemon has told this client.
pub(crate) struct View {
    pub me: u64,
    /// The terminals attached on this connection, by channel.
    pub channels: BTreeMap<u16, String>,
    /// Terminals in the order they were first attached.
    pub terminals: Vec<(String, TermView)>,
    /// The latest replies, each with its number (counting from 0) and the
    /// id of the request it answers.
    pub replies: VecDeque<(usize, Option<u64>, Reply)>,
    /// How many replies have arrived in all: the next one's number.
    pub replied: usize,
    /// How many other messages (output, presence, control, exits) have
    /// arrived: something changed that a repeated question may see.
    pub events: usize,
    /// Channels whose person has stopped reading them: what arrives on
    /// them waits here, unread, and none of their credit is granted back.
    pub unread: BTreeMap<u16, Vec<ServerMsg>>,
    /// The daemon hung up, or sent something unreadable (and why).
    pub closed: Option<String>,
    /// What it was told of the sessions, once it has subscribed.
    pub subscription: Option<Subscription>,
    /// Its execs, reads, writes and puts, by the id of the request that
    /// began each.
    pub transfers: BTreeMap<u64, Transfer>,
    /// The invites it waits on, by the channel each is on.
    pub invites: BTreeMap<u16, InviteView>,
    /// The machines nearby a watch has told it of, kept as told: each one
    /// found, less each one gone.
    pub nearby: Vec<proto::NearbyMachine>,
    /// The latest release its daemon told it last: `None`
    /// until it is told anything of one.
    pub release: Option<Option<String>>,
    /// It may see every session (an owner of the machine), so every
    /// event's seq is one more than the last.
    pub(super) sees_all: bool,
    /// The ids of its `AttachWithHistory` requests not yet answered.
    pub with_history: BTreeSet<u64>,
}

impl View {
    pub fn terminal(&self, name: &str) -> Option<&TermView> {
        self.terminals.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    /// The channel the terminal at `address` is attached on, if it is.
    pub fn channel_of(&self, address: &str) -> Option<u16> {
        self.channels.iter().find(|(_, a)| *a == address).map(|(n, _)| *n)
    }

    /// The terminal at `address` is attached here, and hasn't ended.
    pub fn is_attached(&self, address: &str) -> bool {
        self.channel_of(address).is_some() && self.terminal(address).is_some_and(|t| t.ended.is_none())
    }

    /// Replies numbered `mark` or later (those still kept).
    pub fn replies_since(&self, mark: usize) -> impl Iterator<Item = &Reply> {
        self.replies.iter().filter(move |(n, _, _)| *n >= mark).map(|(_, _, r)| r)
    }

    /// The answer to request `id`, if it has come (and is still kept).
    pub fn answer(&self, id: u64) -> Option<&Reply> {
        self.replies.iter().find(|(_, i, _)| *i == Some(id)).map(|(_, _, r)| r)
    }

    /// Errors among the replies numbered `mark` or later.
    pub fn errors_since(&self, mark: usize) -> impl Iterator<Item = &str> {
        self.replies_since(mark).filter_map(|r| match r {
            Reply::Error(e) => Some(e.as_str()),
            _ => None,
        })
    }
}
