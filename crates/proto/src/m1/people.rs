//! A member's role, a person, and whom a checked end counts, each way:
//! what every area that names someone shares.

use super::checked::{a_fingerprint, fingerprint_bytes, fingerprint_of, required};
use crate::wire::yori::client::m1 as wire;
use crate::{Person, PersonId, Role, Watcher};
use anyhow::{Result, bail};
use wire::person_id::Who;

/// A role as the wire says it: a number this build doesn't know (a later
/// release's role) refuses the message, since every permission rests on
/// roles.
pub(super) fn role_of(number: i32) -> Result<Role> {
    match wire::Role::try_from(number) {
        Ok(wire::Role::Viewer) => Ok(Role::Viewer),
        Ok(wire::Role::Editor) => Ok(Role::Editor),
        Ok(wire::Role::Owner) => Ok(Role::Owner),
        Ok(wire::Role::Unspecified) => bail!("a role is missing"),
        Err(_) => bail!("role {number} isn't one this release knows"),
    }
}

pub(super) fn wire_role(role: Role) -> wire::Role {
    match role {
        Role::Viewer => wire::Role::Viewer,
        Role::Editor => wire::Role::Editor,
        Role::Owner => wire::Role::Owner,
    }
}

pub(super) fn person_of(person: wire::Person) -> Result<Person> {
    Ok(Person {
        name: person.name,
        fingerprint: fingerprint_of(person.fingerprint)?,
        you: person.you,
        this_device: person.this_device,
    })
}

pub(super) fn wire_person(person: &Person) -> wire::Person {
    wire::Person {
        name: person.name.clone(),
        fingerprint: fingerprint_bytes(&person.fingerprint),
        you: person.you,
        this_device: person.this_device,
    }
}

/// A person who may be none.
pub(super) fn maybe_person_of(person: Option<wire::Person>) -> Result<Option<Person>> {
    person.map(person_of).transpose()
}

/// Whom a checked end counts: a member's fingerprint that isn't 8 bytes,
/// or none of the cases this build knows, refuses the message.
pub(super) fn person_id_of(id: wire::PersonId) -> Result<PersonId> {
    Ok(match required("whom a checked end counts", id.who)? {
        Who::Owners(_) => PersonId::Owners,
        Who::Member(bytes) => PersonId::Member(a_fingerprint(bytes)?),
        Who::Connection(id) => PersonId::Connection(id),
    })
}

pub(super) fn wire_person_id(id: &PersonId) -> wire::PersonId {
    let who = match id {
        PersonId::Owners => Who::Owners(wire::person_id::Owners {}),
        PersonId::Member(fingerprint) => Who::Member(fingerprint.0.to_vec()),
        PersonId::Connection(id) => Who::Connection(*id),
    };
    wire::PersonId { who: Some(who) }
}

pub(super) fn watcher_of(watcher: wire::Watcher) -> Result<Watcher> {
    Ok(Watcher { id: person_id_of(required("whom a checked end counts", watcher.id)?)?, name: watcher.name })
}

/// A member's `counted_as`, read: one a later release counts in a way
/// this build doesn't know reads as not said, so the member, and the
/// listing, are still read; one this build knows but can't read refuses
/// the message.
pub(super) fn counted_as_of(watcher: wire::Watcher) -> Result<Option<Watcher>> {
    if watcher.id.as_ref().is_some_and(|id| id.who.is_none()) {
        return Ok(None);
    }
    watcher_of(watcher).map(Some)
}

pub(super) fn wire_watcher(watcher: &Watcher) -> wire::Watcher {
    wire::Watcher { id: Some(wire_person_id(&watcher.id)), name: watcher.name.clone() }
}
