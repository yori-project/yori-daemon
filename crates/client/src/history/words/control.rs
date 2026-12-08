//! How control of a terminal moved, in words: who took it, handed it over
//! or back, or stopped driving, and why.

use super::name;
use crate::{ControlHow, ControlMove, Person};

/// How control of terminal `t` moved.
pub(super) fn control_line(t: &str, moved: &ControlMove) -> String {
    let (from, to) = (moved.from.as_ref().map(name), moved.to.as_ref().map(name));
    match &moved.how {
        ControlHow::Took
        | ControlHow::Handed { .. }
        | ControlHow::HandedBack
        | ControlHow::FirstKey
        | ControlHow::Attached => given_line(&moved.how, t, from, to),
        ControlHow::Released
        | ControlHow::DriverLeft
        | ControlHow::Lowered { .. }
        | ControlHow::Ended
        | ControlHow::TakenPrivate { .. } => stopped_line(&moved.how, t, from, to),
    }
}

/// Control taken, handed over or back, or come to someone; who drives
/// now when what moved it doesn't fit who drove and who drives.
fn given_line(how: &ControlHow, t: &str, from: Option<String>, to: Option<String>) -> String {
    match (how, from, to) {
        (ControlHow::Took, Some(from), Some(to)) => format!("{to} took control of {t} from {from}"),
        (ControlHow::Took, None, Some(to)) => format!("{to} took control of {t}"),
        (ControlHow::Handed { by }, from, Some(to)) => handed_line(&name(by), t, from, &to),
        (ControlHow::HandedBack, Some(from), Some(to)) => format!("{from} handed {t} back to {to}"),
        (ControlHow::HandedBack, Some(from), None) => format!("{from} handed {t} back: nobody drives"),
        (ControlHow::FirstKey, _, Some(to)) => format!("{to} drives {t}: their keys took it"),
        (ControlHow::Attached, _, Some(to)) => format!("{to} drives {t}"),
        (_, _, to) => who_drives(t, to),
    }
}

/// `by` handed `t` to `to`, from `from` when that was someone else.
fn handed_line(by: &str, t: &str, from: Option<String>, to: &str) -> String {
    match from {
        Some(from) if from != by => format!("{by} handed {t} from {from} to {to}"),
        _ => format!("{by} handed {t} to {to}"),
    }
}

/// Someone stopped driving, and why; who drives now when what moved it
/// doesn't fit who drove.
fn stopped_line(how: &ControlHow, t: &str, from: Option<String>, to: Option<String>) -> String {
    match (how, from, to) {
        (ControlHow::Released, Some(from), _) => format!("{from} stopped driving {t}"),
        (ControlHow::DriverLeft, Some(from), _) => format!("{from} left {t}: nobody drives"),
        (ControlHow::Lowered { by, by_an_owner }, Some(from), _) => lowered_line(&from, t, by.as_ref(), *by_an_owner),
        (ControlHow::Ended, Some(from), _) => format!("{from} stopped driving {t}: it ended"),
        (ControlHow::TakenPrivate { by }, Some(from), _) => {
            format!("{from} stopped driving {t}: {} moved it to a private session", name(by))
        }
        (_, _, to) => who_drives(t, to),
    }
}

/// `from` may no longer drive `t`: lowered by an owner, named when in the
/// session.
fn lowered_line(from: &str, t: &str, by: Option<&Person>, by_an_owner: bool) -> String {
    match (by, by_an_owner) {
        (Some(by), _) => format!("{from} stopped driving {t}: {} made them a viewer", name(by)),
        (None, true) => format!("{from} stopped driving {t}: an owner made them a viewer"),
        (None, false) => format!("{from} stopped driving {t}: they're a viewer now"),
    }
}

/// Who drives `t` now, `to`, or nobody.
fn who_drives(t: &str, to: Option<String>) -> String {
    match to {
        Some(to) => format!("{to} drives {t}"),
        None => format!("nobody drives {t}"),
    }
}
