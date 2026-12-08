//! Addresses: the session or terminal an address names (by name, number or
//! id) among those a connection may see.

use super::{Session, Sessions};
use crate::terminal::Terminal;
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_proto::parse_id;

impl Session {
    /// Its terminal `which`: a number, or a name.
    pub(super) fn terminal(&self, which: &str) -> Option<&Arc<Terminal>> {
        match which.parse::<u32>() {
            Ok(n) => self.terminals.iter().find(|t| t.number() == n),
            Err(_) => self.terminals.iter().find(|t| t.name().as_deref() == Some(which)),
        }
    }

    /// `pair/1, pair/build, pair/3`.
    fn addresses(&self) -> String {
        self.terminals.iter().map(|t| t.address()).collect::<Vec<_>>().join(", ")
    }
}

impl Sessions {
    /// The session `name` names (its name, or `#<id>`), if `visible` lets
    /// the connection see it. One it may not see is refused exactly as one
    /// that doesn't exist, so nothing about it is said.
    pub fn find(&self, name: &str, visible: impl Fn(u64) -> bool) -> Result<&Session> {
        match self.existing(name, visible) {
            Some(s) if !s.terminals.is_empty() => Ok(s),
            _ => bail!("no session called {name:?}"),
        }
    }

    /// The session `name` names (its name, or `#<id>`), if `visible` lets
    /// the connection see it, listed or not: one kept only by terminals
    /// held for a holder that isn't answering yet is still the session it
    /// was, and so is its chat.
    pub fn existing(&self, name: &str, visible: impl Fn(u64) -> bool) -> Option<&Session> {
        let found = match parse_id(name) {
            Some(id) => self.by_id.get(&id),
            None => self.named(name),
        };
        found.filter(|s| visible(s.id))
    }

    /// The terminal `address` names (`session/terminal`, `session` when it
    /// has one terminal, `#<terminal id>`, or a session by `#<id>`), among
    /// the sessions `visible` lets the connection see. Never picks one of
    /// several.
    pub fn resolve(&self, address: &str, visible: impl Fn(u64) -> bool) -> Result<Arc<Terminal>> {
        let (session, which) = match address.split_once('/') {
            Some((s, t)) => (s, Some(t)),
            None => (address, None),
        };
        if which.is_none()
            && let Some(id) = parse_id(session)
        {
            // A terminal's id names it; otherwise it may be a session's.
            let by_id = self.by_id.values().filter(|s| visible(s.id)).flat_map(|s| &s.terminals).find(|t| t.id() == id);
            if let Some(t) = by_id {
                return Ok(t.clone());
            }
            if !self.by_id.get(&id).is_some_and(|s| visible(s.id) && !s.terminals.is_empty()) {
                bail!("no terminal or session {address:?}");
            }
        }
        let s = self.find(session, &visible)?;
        match which {
            Some(which) => match s.terminal(which) {
                Some(t) => Ok(t.clone()),
                None => bail!("no terminal {address:?}: {} has {}", s.name, s.addresses()),
            },
            None => match s.terminals.as_slice() {
                [only] => Ok(only.clone()),
                all => bail!("session {} has {} terminals, so say which one: {}", s.name, all.len(), s.addresses()),
            },
        }
    }
}
