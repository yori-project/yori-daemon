//! Every row of the install guard's table, with the real home and `HOME`
//! scratch folders: nothing here writes outside its own folder.

mod app;

use super::{Asked, Install, Verdict, check};
use crate::folder::{Folder, Given, InATrial, RealDefault, WhenEmpty};
use std::path::{Path, PathBuf};

/// A scratch root `s` holding a stand-in real home, `s/alice`.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let root = std::env::temp_dir().join(format!("yori-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("alice")).unwrap();
        Scratch(root.canonicalize().unwrap())
    }

    fn at(&self, rest: &str) -> PathBuf {
        self.0.join(rest)
    }

    fn s(&self) -> String {
        self.0.display().to_string()
    }

    fn alice(&self) -> PathBuf {
        self.at("alice")
    }

    fn folder(&self, rest: &str) -> PathBuf {
        let path = self.at(rest);
        std::fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn set(path: impl AsRef<Path>) -> Given {
    Given::Set(path.as_ref().to_path_buf())
}

/// `yori`'s folders, as `yori check-install` passes them.
fn yori(home: Given, real: Option<&Path>, install_folder: impl AsRef<Path>, yori_home: Given) -> Install {
    let folder = Folder {
        name: "YORI_HOME",
        given: yori_home.clone(),
        when_empty: WhenEmpty::Refused,
        in_a_trial: InATrial::MustBeNamed,
        default: RealDefault::UnderHome(".yori"),
        how_to_set: None,
    };
    Install {
        home,
        real_home: real.map(Path::to_path_buf),
        install_folder: install_folder.as_ref().to_path_buf(),
        yori_home,
        folders: vec![folder],
    }
}

/// `yori`'s check with the real home `s/alice` and `HOME` at it.
fn as_alice(s: &Scratch, install_folder: impl AsRef<Path>, yori_home: Given) -> Result<Verdict, String> {
    let install = yori(set(s.alice()), Some(&s.alice()), install_folder, yori_home);
    check(&install, Asked::Decide).map_err(|refusal| refusal.to_string())
}

fn refused(said: Result<Verdict, String>) -> String {
    said.expect_err("refused")
}

#[test]
fn a_real_install_goes_ahead() {
    let s = Scratch::new("real");
    let bin = s.alice().join(".local/bin");
    assert_eq!(as_alice(&s, &bin, Given::Unset), Ok(Verdict::Real));
    let written = format!("{}//.yori/", s.alice().display());
    assert_eq!(as_alice(&s, &bin, Given::Set(written.into())), Ok(Verdict::Real));
}

#[test]
fn a_link_to_the_real_folders_is_a_real_install() {
    let s = Scratch::new("reallink");
    std::os::unix::fs::symlink(s.folder("alice/.yori"), s.at("home-link")).unwrap();
    std::os::unix::fs::symlink(s.folder("alice/.local/bin"), s.at("bin-link")).unwrap();
    assert_eq!(as_alice(&s, s.at("bin-link"), set(s.at("home-link"))), Ok(Verdict::Real));
}

#[test]
fn another_install_folder_alone_must_name_its_home() {
    let s = Scratch::new("folder");
    let said = refused(as_alice(&s, s.at("bin"), Given::Unset));
    let alice = s.alice().display().to_string();
    assert_eq!(
        said,
        format!(
            "nothing installed: the install folder is {}/bin, not ~/.local/bin, so this is a trial install, and it \
             would still touch your real setup; set YORI_HOME too, to an absolute folder of the same trial other than \
             {alice}/.yori, or install with the defaults",
            s.s()
        )
    );
}

#[test]
fn a_moved_home_alone_may_not_use_the_real_install_folder() {
    let s = Scratch::new("homealone");
    let alice = s.alice().display().to_string();
    let said = refused(as_alice(&s, s.alice().join(".local/bin"), set(s.at("home"))));
    assert_eq!(
        said,
        format!(
            "nothing installed: this is a trial install (YORI_HOME is {}/home, not ~/.yori), but the install folder \
             ({alice}/.local/bin) is the real {alice}/.local/bin; give a folder of the trial instead, or unset \
             YORI_HOME to install for real",
            s.s()
        )
    );
}

#[test]
fn a_trial_with_its_own_folders_goes_ahead_even_before_they_exist() {
    let s = Scratch::new("trial");
    assert_eq!(as_alice(&s, s.at("bin"), set(s.at("home"))), Ok(Verdict::Trial));
    s.folder("bin");
    s.folder("home");
    assert_eq!(as_alice(&s, s.at("bin"), set(s.at("home"))), Ok(Verdict::Trial));
}

#[test]
fn a_trial_home_at_or_inside_the_real_one_is_refused() {
    let s = Scratch::new("realhome");
    let alice = s.alice().display().to_string();
    let said = refused(as_alice(&s, s.at("bin"), set(s.alice().join(".yori"))));
    assert!(
        said.ends_with(&format!(
            "but YORI_HOME ({alice}/.yori) is the real {alice}/.yori; give a folder of the trial instead"
        )),
        "{said}"
    );
    let said = refused(as_alice(&s, s.at("bin"), set(s.alice().join(".yori/x"))));
    assert!(said.contains(&format!("YORI_HOME ({alice}/.yori/x) is inside the real {alice}/.yori;")), "{said}");
}

#[test]
fn a_trial_install_folder_inside_a_real_one_is_refused() {
    let s = Scratch::new("realbin");
    let alice = s.alice().display().to_string();
    let said = refused(as_alice(&s, s.alice().join(".yori/bin"), set(s.at("home"))));
    assert!(
        said.contains(&format!("the install folder ({alice}/.yori/bin) is inside the real {alice}/.yori;")),
        "{said}"
    );
    let said = refused(as_alice(&s, s.alice().join(".local/bin/x"), set(s.at("home"))));
    assert!(said.contains(&format!("is inside the real {alice}/.local/bin;")), "{said}");
    std::os::unix::fs::symlink(s.folder("alice/.local/bin/sub"), s.at("link")).unwrap();
    let said = refused(as_alice(&s, s.at("link/../x"), set(s.at("home"))));
    assert!(said.contains(&format!("is inside the real {alice}/.local/bin;")), "{said}");
}

#[test]
fn a_trial_folder_that_is_or_holds_the_real_home_is_refused() {
    let s = Scratch::new("holds");
    let alice = s.alice().display().to_string();
    let said = refused(as_alice(&s, s.alice(), set(s.at("home"))));
    assert!(said.contains(&format!("but the install folder ({alice}) is the real home {alice};")), "{said}");
    let said = refused(as_alice(&s, &s.0, set(s.at("home"))));
    assert!(said.contains(&format!("the install folder ({}) holds the real home {alice};", s.s())), "{said}");
    let said = refused(as_alice(&s, s.at("bin"), set(s.alice())));
    assert_eq!(
        said,
        format!(
            "nothing installed: this is a trial install (the install folder is {}/bin, not ~/.local/bin; YORI_HOME is \
             {alice}, not ~/.yori), but YORI_HOME ({alice}) is the real home {alice}; give a folder of the trial \
             instead",
            s.s()
        )
    );
    for holding in [s.0.clone(), PathBuf::from("/")] {
        let said = refused(as_alice(&s, s.at("bin"), set(&holding)));
        assert!(said.contains(&format!("holds the real home {alice};")), "{said}");
    }
}

#[test]
fn a_relative_or_empty_folder_is_refused_first_even_for_real() {
    let s = Scratch::new("relative");
    let bin = s.alice().join(".local/bin");
    let relative = "nothing installed: YORI_HOME is rel/home, a relative folder; set it to an absolute one";
    assert_eq!(refused(as_alice(&s, &bin, set("rel/home"))), relative);
    let empty = "nothing installed: YORI_HOME is set but empty; unset it or set it to an absolute folder";
    assert_eq!(refused(as_alice(&s, &bin, Given::Empty)), empty);
    let folder = "nothing installed: the install folder is bin, a relative folder; set it to an absolute one";
    assert_eq!(refused(as_alice(&s, "bin", Given::Unset)), folder);
    let for_real = yori(set(s.alice()), Some(&s.alice()), &bin, set("rel/home"));
    assert_eq!(check(&for_real, Asked::Real).unwrap_err().to_string(), relative);
}

#[test]
fn said_real_skips_the_trial_rule() {
    let s = Scratch::new("saidreal");
    let half = yori(set(s.alice()), Some(&s.alice()), s.at("bin"), Given::Unset);
    assert_eq!(check(&half, Asked::Real), Ok(Verdict::Real));
}

#[test]
fn said_real_still_needs_an_absolute_home_for_a_folder_left_to_its_default() {
    let s = Scratch::new("realnohome");
    let no_home = "nothing installed: HOME isn't set to an absolute folder";
    for home in [Given::Unset, Given::Empty, set("rel")] {
        let defaults = yori(home.clone(), Some(&s.alice()), s.at("bin"), Given::Unset);
        assert_eq!(check(&defaults, Asked::Real).unwrap_err().to_string(), no_home, "{home:?}");
        let named = yori(home, Some(&s.alice()), s.at("bin"), set(s.at("home")));
        assert_eq!(check(&named, Asked::Real), Ok(Verdict::Real), "no default needs HOME");
    }
    let moved_state = app(&s, [set(s.at("apps")), Given::Unset, Given::Unset], set(s.at("state")), Given::Unset);
    let without_home = Install { home: Given::Unset, ..moved_state };
    assert_eq!(check(&without_home, Asked::Real), Ok(Verdict::Real), "XDG_STATE_HOME moves the state folder");
}

#[test]
fn a_moved_home_with_its_defaults_names_its_own_default_home() {
    let s = Scratch::new("movedhome");
    let other = s.folder("other");
    let install = yori(set(&other), Some(&s.alice()), other.join(".local/bin"), Given::Unset);
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    let (o, alice) = (other.display(), s.alice().display().to_string());
    assert_eq!(
        said,
        format!(
            "nothing installed: HOME is {o}, not your home {alice}, so this is a trial install, and it would still \
             touch your real setup; set YORI_HOME too, to an absolute folder of the same trial other than {o}/.yori, \
             or install with the defaults"
        )
    );
}

#[test]
fn a_home_that_is_home_goes_ahead_as_the_tests_homes_do() {
    let s = Scratch::new("testhomes");
    let home = s.folder("t");
    let install = yori(set(&home), Some(&s.alice()), s.at("bins/bin"), set(&home));
    assert_eq!(check(&install, Asked::Decide), Ok(Verdict::Trial));
}

#[test]
fn a_moved_homes_own_default_or_a_folder_holding_it_is_refused() {
    let s = Scratch::new("homesdefault");
    let home = s.folder("t");
    let h = home.display();
    let install = yori(set(&home), Some(&s.alice()), s.at("bin"), set(home.join(".yori")));
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    assert!(
        said.ends_with(&format!(
            "but YORI_HOME ({h}/.yori) is HOME's default {h}/.yori, and a HOME other than yours may be someone's real \
             one; give a folder of the trial instead"
        )),
        "{said}"
    );
    let inner = s.folder("t/home");
    let install = yori(set(&inner), Some(&s.alice()), s.at("bin"), set(&home));
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    assert!(
        said.ends_with(&format!(
            "but YORI_HOME ({h}) holds HOME, which may be someone's real home; give a folder of the trial instead"
        )),
        "{said}"
    );
}

#[test]
fn a_home_someone_else_owns_may_not_be_the_trials_home() {
    // SAFETY: getuid has no preconditions.
    if unsafe { libc::getuid() } == 0 {
        return;
    }
    let s = Scratch::new("notowned");
    let theirs = Path::new("/usr");
    let install = yori(set(theirs), Some(&s.alice()), s.at("bin"), set(theirs));
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    assert!(said.contains("but YORI_HOME (/usr) is HOME, which may be someone's real home;"), "{said}");
}

#[test]
fn without_an_absolute_home_only_the_real_homes_defaults_are_known() {
    let s = Scratch::new("nohome");
    for home in [Given::Unset, set("rel")] {
        let install = yori(home.clone(), Some(&s.alice()), s.at("bin"), Given::Unset);
        let said = check(&install, Asked::Decide).unwrap_err().to_string();
        assert!(
            said.starts_with("nothing installed: HOME isn't set to an absolute folder; the install folder is"),
            "{said}"
        );
        assert!(said.contains("set YORI_HOME too, to an absolute folder of the same trial, or install"), "{said}");
        let install = yori(home, Some(&s.alice()), s.at("bin"), set(s.at("home")));
        assert_eq!(check(&install, Asked::Decide), Ok(Verdict::Trial));
    }
}

#[test]
fn without_a_real_home_home_stands_for_it() {
    let s = Scratch::new("noreal");
    let install = yori(set(s.alice()), None, s.alice().join(".local/bin"), Given::Unset);
    assert_eq!(check(&install, Asked::Decide), Ok(Verdict::Real));
    let install = yori(set(s.alice()), None, s.at("bin"), set(s.alice().join(".yori")));
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    assert!(said.contains(&format!("is the real {}/.yori;", s.alice().display())), "{said}");
}

/// An app-like program's folders: a data folder that must be named, with
/// another way to set it; a state folder under `XDG_STATE_HOME`; a config
/// folder checked when given; empty taken as unset.
fn app(s: &Scratch, given: [Given; 3], state: Given, yori_home: Given) -> Install {
    let folder = |name, given, in_a_trial, default, how_to_set| Folder {
        name,
        given,
        when_empty: WhenEmpty::Unset,
        in_a_trial,
        default,
        how_to_set,
    };
    let [data, app_home, config] = given;
    let state_default =
        RealDefault::UnderVariable { variable: state, below: "yori", or_under_home: ".local/state/yori" };
    let config_default =
        RealDefault::UnderVariable { variable: Given::Unset, below: "yori", or_under_home: ".config/yori" };
    let folders = vec![
        folder("APPS", data, InATrial::MustBeNamed, RealDefault::UnderHome("Apps"), Some(" (`set-apps` sets APPS)")),
        folder("APP_HOME", app_home, InATrial::MustBeNamed, state_default, None),
        folder("CONFIG", config, InATrial::CheckedWhenGiven, config_default, None),
    ];
    Install { home: set(s.alice()), real_home: Some(s.alice()), install_folder: s.at("bin"), yori_home, folders }
}

#[test]
fn a_program_names_every_folder_a_trial_must_give_and_how_to_set_it() {
    let s = Scratch::new("appnames");
    let install = app(&s, [Given::Empty, Given::Unset, Given::Unset], Given::Unset, Given::Unset);
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    assert!(
        said.ends_with(
            "set APPS and APP_HOME too, each to an absolute folder of the same trial (`set-apps` sets APPS), or install \
             with the defaults"
        ),
        "{said}"
    );
    let install = app(&s, [set(s.at("apps")), Given::Unset, Given::Unset], Given::Unset, Given::Unset);
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    let alice = s.alice().display().to_string();
    assert!(
        said.contains(&format!("to an absolute folder of the same trial other than {alice}/.local/state/yori,")),
        "{said}"
    );
}

#[test]
fn a_programs_defaults_follow_the_variable_that_moves_them() {
    let s = Scratch::new("appstate");
    let all = |app_home: PathBuf| [set(s.at("apps")), set(app_home), Given::Unset];
    let real_state = all(s.alice().join(".local/state/yori"));
    let said = check(&app(&s, real_state, Given::Unset, set(s.at("home"))), Asked::Decide).unwrap_err().to_string();
    assert!(said.contains("APP_HOME (") && said.contains("is the real"), "{said}");
    // XDG_STATE_HOME set: the real state folder is under it, and the one
    // under the home is still compared (another shell may not set it).
    let moved = set(s.at("state"));
    let at_home = all(s.alice().join(".local/state/yori"));
    let said = check(&app(&s, at_home, moved.clone(), set(s.at("home"))), Asked::Decide).unwrap_err().to_string();
    assert!(said.contains(&format!("is the real {}/.local/state/yori;", s.alice().display())), "{said}");
    let under_it = all(s.at("state/yori/x"));
    let said = check(&app(&s, under_it, moved, set(s.at("home"))), Asked::Decide).unwrap_err().to_string();
    assert!(said.contains(&format!("is inside the real {}/state/yori;", s.s())), "{said}");
    let config = [set(s.at("apps")), set(s.at("app")), set(s.alice().join(".config/yori"))];
    let said = check(&app(&s, config, Given::Unset, Given::Unset), Asked::Decide).unwrap_err().to_string();
    assert!(said.contains("CONFIG (") && said.contains("is the real"), "{said}");
}

#[test]
fn another_programs_home_makes_a_trial_but_isnt_compared() {
    let s = Scratch::new("appyori");
    let defaults = [Given::Unset, Given::Unset, Given::Unset];
    let mut install = app(&s, defaults.clone(), Given::Unset, Given::Empty);
    install.install_folder = s.alice().join(".local/bin");
    assert_eq!(check(&install, Asked::Decide), Ok(Verdict::Real), "an empty YORI_HOME is no reason");
    install.yori_home = set(s.at("home"));
    let said = check(&install, Asked::Decide).unwrap_err().to_string();
    assert!(said.starts_with(&format!("nothing installed: YORI_HOME is {}/home, not ~/.yori, so", s.s())), "{said}");
    let given = [set(s.at("apps")), set(s.alice().join(".yori")), Given::Unset];
    let mut install = app(&s, given, Given::Unset, set(s.at("home")));
    install.install_folder = s.at("bin");
    assert_eq!(check(&install, Asked::Decide), Ok(Verdict::Trial), "the app's folders aren't compared with ~/.yori");
}
