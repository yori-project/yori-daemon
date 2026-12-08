//! The sessions a subscribed client is told about: the snapshot with every
//! event applied in turn, how each subscription began, and anything that came
//! out of order.

use yori_proto::{self as proto, Resume, ServerMsg, SessionInfo};

/// How a subscription began, or began again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Begun {
    /// A snapshot, in this epoch at this seq; `missed`: `Missed` came
    /// first; `before`: where the client was until then.
    Snapshot { epoch: u64, seq: u64, missed: bool, before: Option<Resume> },
    /// The events after the seq it had (in this epoch) were still kept, up
    /// to this one.
    Resumed { epoch: u64, seq: u64 },
}

/// The sessions a subscribed client was told about.
#[derive(Debug, Clone, Default)]
pub(crate) struct Subscription {
    /// Where it is: the epoch and the seq of the last event applied.
    pub at: Option<Resume>,
    pub sessions: Vec<SessionInfo>,
    /// The machine's pins, if it was sent them (an owner of the machine).
    pub pins: Option<yori_proto::Pins>,
    /// How it began, each time (across reconnects).
    pub begun: Vec<Begun>,
    /// How many events it applied, across reconnects.
    pub events: usize,
    /// Anything out of order: an event before any snapshot, a seq again or
    /// going back, or (for a client that sees every session) one missing.
    pub problems: Vec<String>,
    /// Every session it was ever told of, by name: in a snapshot, or after
    /// an event.
    pub ever: std::collections::BTreeSet<String>,
    /// Every seen turn it was told of each terminal's agent,
    /// by the terminal's id: in a snapshot, or in an event.
    pub seen_told: std::collections::BTreeSet<(u64, u64)>,
    /// Every terminal it was told was taken into a private session, by its
    /// address as its listing had it then: who took it, and the session it went
    /// to, where it was told that.
    pub taken_private: Vec<(String, proto::Person, Option<u64>)>,
    /// `Missed` came: the next snapshot replaces everything.
    missed: bool,
}

impl Subscription {
    pub(super) fn apply(&mut self, msg: &ServerMsg, sees_all: bool) {
        self.take(msg, sees_all);
        self.ever.extend(self.sessions.iter().map(|s| s.name.clone()));
        let told: Vec<&yori_proto::TerminalInfo> = match msg {
            ServerMsg::Snapshot { sessions, .. } => sessions.iter().flat_map(|s| &s.terminals).collect(),
            ServerMsg::Event { change: yori_proto::Change::Terminal { terminal, .. }, .. } => vec![terminal],
            ServerMsg::Event { change: yori_proto::Change::SessionAdded(s), .. } => s.terminals.iter().collect(),
            _ => Vec::new(),
        };
        for t in told {
            if let Some(a) = &t.agent {
                self.seen_told.insert((t.id, a.seen));
            }
        }
    }

    fn take(&mut self, msg: &ServerMsg, sees_all: bool) {
        match msg {
            ServerMsg::Missed => self.missed = true,
            ServerMsg::Snapshot { epoch, seq, sessions, pins, .. } => {
                if let Some(at) = self.at
                    && at.epoch == *epoch
                    && at.seq > *seq
                {
                    self.problems.push(format!("a snapshot at seq {seq} came after seq {}, in one epoch", at.seq));
                }
                let before = self.at.replace(Resume { epoch: *epoch, seq: *seq });
                self.sessions.clone_from(sessions);
                self.pins.clone_from(pins);
                let missed = std::mem::take(&mut self.missed);
                self.begun.push(Begun::Snapshot { epoch: *epoch, seq: *seq, missed, before });
            }
            ServerMsg::Resumed { seq, .. } => match self.at {
                Some(at) => self.begun.push(Begun::Resumed { epoch: at.epoch, seq: *seq }),
                None => self.problems.push("resumed without having subscribed".into()),
            },
            ServerMsg::Event { seq, change } => {
                let Some(at) = &mut self.at else {
                    self.problems.push(format!("event {seq} came before any snapshot"));
                    return;
                };
                if *seq <= at.seq {
                    self.problems.push(format!("event {seq} came after event {}", at.seq));
                } else if sees_all && *seq != at.seq + 1 {
                    self.problems.push(format!("events {} to {} never came", at.seq + 1, seq - 1));
                }
                at.seq = *seq;
                if let yori_proto::Change::TakenPrivate { session, terminal, by, to } = change {
                    let address = self
                        .sessions
                        .iter()
                        .find(|s| s.id == *session)
                        .and_then(|s| s.terminals.iter().find(|t| t.id == *terminal).map(|t| (s, t)))
                        .map(|(s, t)| format!("{}/{}", s.name, t.name.clone().unwrap_or_else(|| t.number.to_string())));
                    self.taken_private.push((address.unwrap_or_else(|| proto::id_address(*terminal)), by.clone(), *to));
                }
                change.apply(&mut self.sessions);
                change.apply_pins(&mut self.pins);
                self.events += 1;
            }
            _ => {}
        }
    }
}
