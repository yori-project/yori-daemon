//! Whom a checked end counts as on a terminal, and how it names them: the
//! one rule behind both the listing's `counted_as` and a refusal's
//! `Watched`, so a client that takes its others from the listing names
//! exactly whom the daemon counts.

use crate::terminal::Person;
use yori_proto::{Fingerprint, PersonId, Watcher};

/// Who asks (or is told the listing): a connection, the person it is
/// (D26), and this machine's name, which names its owners to a member.
#[derive(Clone, Copy)]
pub struct Asker<'a> {
    pub conn: u64,
    pub person: Person,
    pub machine: &'a str,
}

/// One connection on a terminal, or in a session: its member id, the
/// person it is, and its name and key's fingerprint as the listing gives
/// them.
pub struct Connection<'a> {
    pub id: u64,
    pub person: Person,
    pub name: &'a str,
    pub fingerprint: Option<Fingerprint>,
}

/// How `asker` counts `on`: each of the asker's own connections by
/// itself (named by its device: this machine's name for its own socket);
/// this machine's owners as one person, named by this machine's name; a
/// member by their key's fingerprint; a connection that is nobody else
/// by itself.
pub fn counted_as(asker: Asker<'_>, on: &Connection<'_>) -> Watcher {
    let own = on.id == asker.conn || on.person == asker.person;
    let id = match on.person {
        _ if own => PersonId::Connection(on.id),
        Person::Owner => PersonId::Owners,
        Person::Key(key) => PersonId::Member(yori_net::fingerprint(&key)),
        Person::Connection(_) => PersonId::Connection(on.id),
    };
    let by_machine = match id {
        PersonId::Owners => true,
        PersonId::Connection(_) => on.person == Person::Owner && on.fingerprint.is_none(),
        PersonId::Member(_) => false,
    };
    let name = if by_machine { asker.machine } else { on.name };
    Watcher { id, name: name.to_string() }
}

/// Everyone `on` (in the listing's order of members) as `asker` counts
/// them, but the asker's own connection: each once, where first met.
pub fn counted_on<'a>(asker: Asker<'_>, on: impl IntoIterator<Item = Connection<'a>>) -> Vec<Watcher> {
    let mut counted: Vec<Watcher> = Vec::new();
    for c in on.into_iter().filter(|c| c.id != asker.conn) {
        let w = counted_as(asker, &c);
        if !counted.iter().any(|seen| seen.id == w.id) {
            counted.push(w);
        }
    }
    counted
}

#[cfg(test)]
mod tests;
