//! Why nothing may be installed, in words for the person: what each
//! refusal says, in one place.

use crate::trial::Reason;
use std::fmt;
use std::path::Path;

/// Why an install may not go ahead: one line, naming the folder, what it
/// is, why, and what to do. The program asking says it after its own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

/// How a trial's folder stands to a real one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Relation {
    Is,
    IsInside,
    Holds,
}

impl Relation {
    fn words(self) -> &'static str {
        match self {
            Relation::Is => "is",
            Relation::IsInside => "is inside",
            Relation::Holds => "holds",
        }
    }
}

/// A trial's folder and what makes it one.
pub(crate) struct Trial<'a> {
    pub(crate) reasons: &'a [Reason],
    /// The folder's name in messages (`YORI_HOME`, `the install folder`).
    pub(crate) name: &'a str,
    pub(crate) folder: &'a Path,
    pub(crate) relation: Relation,
}

impl Trial<'_> {
    /// `this is a trial install (…), but YORI_HOME (/x) is`.
    fn opening(&self) -> String {
        format!(
            "nothing installed: this is a trial install ({}), but {} ({}) {}",
            joined(self.reasons),
            self.name,
            self.folder.display(),
            self.relation.words()
        )
    }

    /// Unsetting `YORI_HOME` would make it a real install: a trial
    /// daemon's terminals carry their `YORI_HOME`, so a person can be in a
    /// trial without knowing it.
    fn for_real(&self) -> &'static str {
        match self.reasons {
            [Reason::YoriHomeMoved(_)] => ", or unset YORI_HOME to install for real",
            _ => "",
        }
    }
}

impl Refusal {
    pub(crate) fn relative(name: &str, folder: &Path) -> Refusal {
        Refusal(format!(
            "nothing installed: {name} is {}, a relative folder; set it to an absolute one",
            folder.display()
        ))
    }

    pub(crate) fn empty(name: &str) -> Refusal {
        Refusal(format!("nothing installed: {name} is set but empty; unset it or set it to an absolute folder"))
    }

    /// `Yori.app` in `folder`, with the person's real homes: opened where
    /// it was downloaded, never moved into place.
    pub(crate) fn app_elsewhere(folder: &Path) -> Refusal {
        Refusal(format!(
            "nothing installed: Yori.app is in {}, not in an Applications folder; quit Yori, move Yori.app to \
             /Applications and open it from there",
            folder.display()
        ))
    }

    /// A real install with a folder left to its default under `HOME`, and
    /// no `HOME` to find it under.
    pub(crate) fn home_not_absolute() -> Refusal {
        Refusal(format!("nothing installed: {}", Reason::HomeNotAbsolute))
    }

    /// A trial that doesn't name `missing`. `other_than` is the one
    /// missing folder's default, which naming it there would be refused.
    pub(crate) fn unnamed(reasons: &[Reason], missing: &[&str], other_than: Option<&Path>, how: &str) -> Refusal {
        let to = if missing.len() == 1 { "to" } else { "each to" };
        let other_than = other_than.map(|default| format!(" other than {}", default.display())).unwrap_or_default();
        Refusal(format!(
            "nothing installed: {}, so this is a trial install, and it would still touch your real setup; set {} \
             too, {to} an absolute folder of the same trial{other_than}{how}, or install with the defaults",
            joined(reasons),
            listed(missing),
        ))
    }

    pub(crate) fn real_home(trial: &Trial, real: &Path) -> Refusal {
        Refusal(format!(
            "{} the real home {}; give a folder of the trial instead{}",
            trial.opening(),
            real.display(),
            trial.for_real()
        ))
    }

    pub(crate) fn home(trial: &Trial) -> Refusal {
        Refusal(format!(
            "{} HOME, which may be someone's real home; give a folder of the trial instead",
            trial.opening()
        ))
    }

    pub(crate) fn real_default(trial: &Trial, default: &Path) -> Refusal {
        Refusal(format!(
            "{} the real {}; give a folder of the trial instead{}",
            trial.opening(),
            default.display(),
            trial.for_real()
        ))
    }

    pub(crate) fn home_default(trial: &Trial, default: &Path) -> Refusal {
        Refusal(format!(
            "{} HOME's default {}, and a HOME other than yours may be someone's real one; give a folder of the \
             trial instead",
            trial.opening(),
            default.display()
        ))
    }
}

fn joined(reasons: &[Reason]) -> String {
    reasons.iter().map(Reason::to_string).collect::<Vec<_>>().join("; ")
}

/// `a, b and c`.
fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}
