//! The two homes an install is compared with: `HOME`, and the real one.

use crate::location::Located;
use std::path::{Path, PathBuf};

/// A folder as given, for what is said, and where it is, for comparing.
pub(crate) struct At {
    pub(crate) path: PathBuf,
    pub(crate) located: Located,
}

impl At {
    pub(crate) fn of(path: &Path) -> At {
        At { path: path.to_path_buf(), located: Located::of(path) }
    }
}

/// `HOME`, when it is an absolute folder, and the real home, when known.
pub(crate) struct Homes {
    home: Option<At>,
    real: Option<At>,
}

impl Homes {
    pub(crate) fn locate(home: Option<&Path>, real: Option<&Path>) -> Homes {
        Homes { home: home.map(At::of), real: real.map(At::of) }
    }

    /// `HOME`, when it is an absolute folder.
    pub(crate) fn home(&self) -> Option<&At> {
        self.home.as_ref()
    }

    /// The real home; or, when the user database has none, `HOME`
    /// standing for it.
    pub(crate) fn real(&self) -> Option<&At> {
        self.real.as_ref().or(self.home.as_ref())
    }

    /// `HOME` and the real home, when they are two folders.
    pub(crate) fn apart(&self) -> Option<(&At, &At)> {
        match (&self.home, &self.real) {
            (Some(home), Some(real)) if !home.located.is_same(&real.located) => Some((home, real)),
            _ => None,
        }
    }
}
