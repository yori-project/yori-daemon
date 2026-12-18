//! Which home-relative paths this machine searches for repositories.

use super::SETTINGS_FILE;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

const PERSONAL: [&str; 8] = ["Desktop", "Downloads", "Photos", "Pictures", "Music", "Movies", "Videos", "Library"];

/// The machine's `[worktrees]` lists. An empty path is the home itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktrees {
    roots: BTreeSet<PathBuf>,
    exclude: BTreeSet<PathBuf>,
}

impl Default for Worktrees {
    fn default() -> Self {
        Self { roots: BTreeSet::from([PathBuf::new()]), exclude: PERSONAL.into_iter().map(PathBuf::from).collect() }
    }
}

impl Worktrees {
    pub(super) fn parse(value: &toml::Value, said: &mut Vec<String>) -> Self {
        Self::read(value).unwrap_or_else(|why| {
            said.push(format!("{SETTINGS_FILE}: {why}. Worktree discovery is disabled"));
            Self { roots: BTreeSet::new(), ..Self::default() }
        })
    }

    fn read(value: &toml::Value) -> Result<Self, String> {
        let table = value.as_table().ok_or("worktrees must be a table ([worktrees])")?;
        let mut search = Self::default();
        for (key, value) in table {
            let paths = match key.as_str() {
                "roots" => &mut search.roots,
                "exclude" => &mut search.exclude,
                other => return Err(format!("unknown setting worktrees.{other}")),
            };
            *paths = folders(value)
                .ok_or_else(|| format!("worktrees.{key} must be a list of home-relative paths without .."))?;
        }
        Ok(search)
    }

    pub(crate) fn excluded(&self, relative: &Path) -> bool {
        relative.ancestors().any(|ancestor| self.exclude.contains(ancestor))
    }

    pub(crate) fn under_root(&self, relative: &Path) -> bool {
        relative.ancestors().any(|ancestor| self.roots.contains(ancestor))
    }

    /// Only the nearest root in path order can be the first descendant.
    pub(crate) fn leads_to_root(&self, relative: &Path) -> bool {
        self.roots.range(relative.to_path_buf()..).next().is_some_and(|root| root.starts_with(relative))
    }
}

fn folders(value: &toml::Value) -> Option<BTreeSet<PathBuf>> {
    value.as_array()?.iter().map(|item| folder(item.as_str()?)).collect()
}

fn folder(name: &str) -> Option<PathBuf> {
    if name.trim().is_empty() || name.contains('\0') {
        return None;
    }
    let mut folder = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(name) => folder.push(name),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn malformed_settings_never_widen_the_search() {
        for bad in ["roots = 1", "exclude = ['..']", "roots = ['/']", "roots = ['src', '']", "excldue = []"] {
            let (settings, warnings) = Settings::parse(&format!("[worktrees]\n{bad}"));
            assert!(settings.worktrees.roots.is_empty(), "{bad}");
            assert!(warnings[0].contains("disabled"));
        }
    }

    #[test]
    fn home_and_empty_exclusions_are_explicit_overrides() {
        let (settings, warnings) = Settings::parse("[worktrees]\nroots = ['.']\nexclude = []");
        assert!(warnings.is_empty());
        assert!(settings.worktrees.under_root(Path::new("Desktop")));
        assert!(!settings.worktrees.excluded(Path::new("Desktop")));
    }
}
