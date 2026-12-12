//! Legacy's people and control moves as Yori's own.

use crate::legacy::{ControlHow, ControlMove, Person};

impl From<Person> for crate::Person {
    fn from(person: Person) -> crate::Person {
        crate::Person {
            name: person.name,
            fingerprint: person.fingerprint.map(Into::into),
            you: person.you,
            this_device: false,
        }
    }
}

impl From<ControlMove> for crate::ControlMove {
    fn from(moved: ControlMove) -> crate::ControlMove {
        crate::ControlMove { from: moved.from.map(Into::into), to: moved.to.map(Into::into), how: moved.how.into() }
    }
}

impl From<ControlHow> for crate::ControlHow {
    fn from(how: ControlHow) -> crate::ControlHow {
        match how {
            ControlHow::Handed { by } => crate::ControlHow::Handed { by: by.into() },
            ControlHow::Lowered { by, owner } => crate::ControlHow::Lowered { by: by.map(Into::into), owner },
            ControlHow::TakenPrivate { by } => crate::ControlHow::TakenPrivate { by: by.into() },
            plain => plain_how(plain),
        }
    }
}

/// A move that says nothing more than which it is.
fn plain_how(how: ControlHow) -> crate::ControlHow {
    match how {
        ControlHow::Took => crate::ControlHow::Took,
        ControlHow::HandedBack => crate::ControlHow::HandedBack,
        ControlHow::FirstKey => crate::ControlHow::FirstKey,
        ControlHow::Attached => crate::ControlHow::Attached,
        ControlHow::Released => crate::ControlHow::Released,
        ControlHow::DriverLeft => crate::ControlHow::DriverLeft,
        ControlHow::Ended => crate::ControlHow::Ended,
        _ => unreachable!("only a move that says nothing more comes here"),
    }
}
