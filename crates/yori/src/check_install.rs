//! `yori check-install [--real] [--] <install folder>`: whether installing
//! this `yori` into that folder may go ahead with this environment's
//! `YORI_HOME` and `HOME`, by the one rule every install of Yori follows
//! (`yori-install-folders`). Install scripts run it before anything else,
//! and `yori update` runs the same check on its own folder. It reads the
//! environment, the user database and the file system: it makes no folder,
//! writes no file and asks no daemon.

use anyhow::Result;
use std::ffi::OsString;
use std::path::Path;
use yori_install_folders::check::{Asked, Install, check, check_app};
use yori_install_folders::folder::{Folder, Given, InATrial, RealDefault, WhenEmpty};
use yori_install_folders::{YORI_HOME_DEFAULT, real_home};

/// Refuse, saying why, unless installing into `install_folder` may go ahead.
pub fn run(install_folder: &Path, asked: Asked) -> Result<()> {
    let install = install_of(|name| std::env::var_os(name), install_folder, real_home::real_home());
    check(&install, asked)?;
    Ok(())
}

/// [`run`] for `Yori.app` with its own `yori` inside, in `apps_folder`.
pub fn run_for_app(apps_folder: &Path, asked: Asked) -> Result<()> {
    let install = install_of(|name| std::env::var_os(name), apps_folder, real_home::real_home());
    check_app(&install, asked)?;
    Ok(())
}

/// What `yori`'s check is given: its home, `YORI_HOME` read raw (an empty
/// one is no folder, refused, where `home::path` would take it as `""`),
/// whose default is `HOME`'s `.yori`, and the install folder.
fn install_of(
    var: impl Fn(&str) -> Option<OsString>,
    install_folder: &Path,
    real_home: Option<std::path::PathBuf>,
) -> Install {
    let yori_home = Given::of(var("YORI_HOME"));
    let home = Folder {
        name: "YORI_HOME",
        given: yori_home.clone(),
        when_empty: WhenEmpty::Refused,
        in_a_trial: InATrial::MustBeNamed,
        default: RealDefault::UnderHome(YORI_HOME_DEFAULT),
        how_to_set: None,
    };
    Install {
        home: Given::of(var("HOME")),
        real_home,
        install_folder: install_folder.to_path_buf(),
        yori_home,
        folders: vec![home],
    }
}

#[cfg(test)]
mod tests {
    use super::install_of;
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use yori_install_folders::folder::{Given, InATrial, RealDefault, WhenEmpty};

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn its_home_is_read_raw_and_named_in_a_trial() {
        let bin = Path::new("/tmp/s/bin");
        let unset = install_of(env(&[("HOME", "/tmp/s/h")]), bin, None);
        assert_eq!((unset.home, unset.yori_home), (Given::Set("/tmp/s/h".into()), Given::Unset));
        let empty = install_of(env(&[("YORI_HOME", "")]), bin, None);
        assert_eq!((empty.home, &empty.yori_home), (Given::Unset, &Given::Empty));
        assert_eq!(empty.folders[0].given, Given::Empty);
        let set = install_of(env(&[("YORI_HOME", "rel/home")]), bin, Some(PathBuf::from("/r")));
        assert_eq!(set.yori_home, Given::Set("rel/home".into()));
        assert_eq!(set.real_home.as_deref(), Some(Path::new("/r")));
        let [home] = set.folders.as_slice() else { panic!("yori checks one folder besides the install folder") };
        assert_eq!((home.name, &home.given), ("YORI_HOME", &Given::Set("rel/home".into())));
        assert_eq!((home.when_empty, home.in_a_trial), (WhenEmpty::Refused, InATrial::MustBeNamed));
    }

    #[test]
    fn its_default_home_is_the_one_home_path_takes() {
        let install = install_of(env(&[]), Path::new("/tmp/s/bin"), None);
        assert_eq!(install.folders[0].default, RealDefault::UnderHome(".yori"));
        assert_eq!(install.install_folder, Path::new("/tmp/s/bin"));
    }
}
