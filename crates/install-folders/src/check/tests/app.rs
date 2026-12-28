//! The guard's rows for `Yori.app` with its own `yori` inside, whose real
//! folders are the Applications ones.

use super::{Scratch, as_alice, refused, set, yori};
use crate::check::{Asked, Verdict, check_app};
use crate::folder::Given;
use std::path::Path;

/// `yori`'s check of the `Yori.app` in `apps`, the real home `s/alice` and
/// `HOME` at it.
fn app_as_alice(s: &Scratch, apps: impl AsRef<Path>, yori_home: Given) -> Result<Verdict, String> {
    let install = yori(set(s.alice()), Some(&s.alice()), apps, yori_home);
    check_app(&install, Asked::Decide).map_err(|refusal| refusal.to_string())
}

#[test]
fn an_app_in_an_applications_folder_is_a_real_install() {
    let s = Scratch::new("app-real");
    let own = s.alice().join("Applications");
    for apps in [Path::new("/Applications"), own.as_path()] {
        assert_eq!(app_as_alice(&s, apps, Given::Unset), Ok(Verdict::Real), "{}", apps.display());
        let its_home = set(s.alice().join(".yori"));
        assert_eq!(app_as_alice(&s, apps, its_home), Ok(Verdict::Real), "{}", apps.display());
    }
}

#[test]
fn an_app_elsewhere_with_the_real_home_is_told_to_move() {
    let s = Scratch::new("app-elsewhere");
    let wanted = format!(
        "nothing installed: Yori.app is in {}/Downloads, not in an Applications folder; quit Yori, move Yori.app to \
         /Applications and open it from there",
        s.s()
    );
    for yori_home in [Given::Unset, set(s.alice().join(".yori"))] {
        assert_eq!(refused(app_as_alice(&s, s.at("Downloads"), yori_home)), wanted);
    }
}

#[test]
fn a_trial_app_keeps_clear_of_the_real_applications_folders() {
    let s = Scratch::new("app-trial");
    let trial_home = || set(s.at("home"));
    assert_eq!(app_as_alice(&s, s.at("Applications"), trial_home()), Ok(Verdict::Trial));
    let own = s.alice().join("Applications");
    for apps in [Path::new("/Applications"), own.as_path()] {
        let said = refused(app_as_alice(&s, apps, trial_home()));
        let place = apps.display();
        assert!(said.contains(&format!("the install folder ({place}) is the real {place};")), "{said}");
    }
}

#[test]
fn a_binary_in_an_applications_folder_is_still_a_trial() {
    let s = Scratch::new("app-binary");
    let said = refused(as_alice(&s, "/Applications", Given::Unset));
    assert!(said.contains("the install folder is /Applications, not ~/.local/bin"), "{said}");
}
