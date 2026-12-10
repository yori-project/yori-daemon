//! A member's role and a person, each way: what every area that names
//! someone shares.

use super::checked::{fingerprint_bytes, fingerprint_of};
use crate::wire::yori::client::m1 as wire;
use crate::{Person, Role};
use anyhow::{Result, bail};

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
    Ok(Person { name: person.name, fingerprint: fingerprint_of(person.fingerprint)?, you: person.you })
}

pub(super) fn wire_person(person: &Person) -> wire::Person {
    wire::Person { name: person.name.clone(), fingerprint: fingerprint_bytes(&person.fingerprint), you: person.you }
}

/// A person who may be none.
pub(super) fn maybe_person_of(person: Option<wire::Person>) -> Result<Option<Person>> {
    person.map(person_of).transpose()
}
