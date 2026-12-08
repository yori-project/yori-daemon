//! The install script (`scripts/install.sh`, what `just install` runs)
//! installing this build's `yori` (`YORI_INSTALL_FROM`), with
//! `YORI_TEST_REAL_HOME` and `HOME` the same scratch folder, standing for
//! the person's real home (only a debug build takes it). A real install
//! goes ahead and lands there; every refusal says why, exits 1, writes
//! nothing anywhere in the scratch folder, and asks no daemon: a listener
//! at the daemon socket of the home in effect is never connected to.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// A scratch folder, `root`, holding the stand-in real home, `root/real`.
struct Stand {
    root: PathBuf,
}

impl Stand {
    fn new(name: &str) -> Stand {
        // Short: a socket's path must fit in 108 bytes.
        let root = PathBuf::from(format!("/tmp/yori-ti-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("real")).unwrap();
        Stand { root }
    }

    fn at(&self, rest: &str) -> PathBuf {
        self.root.join(rest)
    }

    fn real(&self) -> PathBuf {
        self.at("real")
    }

    /// The install script into `dir` with `args` before it, run in the
    /// scratch folder with a bare environment, `env` added: whether it
    /// exited 0, its exit code, and what it said.
    fn install(&self, yori: &Path, args: &[&str], dir: &Path, env: &[(&str, OsString)]) -> (Option<i32>, String) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh");
        let out = Command::new("/bin/bash")
            .arg(script)
            .args(args)
            .arg(dir)
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.real())
            .env("YORI_TEST_REAL_HOME", self.real())
            .env("YORI_INSTALL_FROM", yori)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .expect("running the install script");
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        (out.status.code(), said)
    }

    /// A shell script at `rest` running `body`, standing for a `yori`.
    fn program(&self, rest: &str, body: &str) -> PathBuf {
        let path = self.at(rest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path
    }

    /// Every path under the scratch folder.
    fn paths(&self) -> BTreeSet<PathBuf> {
        fn walk(dir: &Path, out: &mut BTreeSet<PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    walk(&path, out);
                }
                out.insert(path);
            }
        }
        let mut paths = BTreeSet::new();
        walk(&self.root, &mut paths);
        paths
    }

    /// The script, refused: exit 1, `wanted` one of the lines it said,
    /// nothing written, and no connection to a listener at `home`'s daemon
    /// socket (which `yori --version` and `yori restart --check` would make).
    fn refused(&self, yori: &Path, dir: &Path, env: &[(&str, OsString)], home: &Path, wanted: &str) {
        let daemon = Daemon::at(home);
        let before = self.paths();
        let (code, said) = self.install(yori, &[], dir, env);
        assert_eq!(daemon.asked(), 0, "no daemon asked: {said}");
        assert_eq!(code, Some(1), "{said}");
        assert!(said.lines().any(|line| line == wanted), "wanted:\n{wanted}\nsaid:\n{said}");
        assert_eq!(self.paths(), before, "nothing written: {said}");
    }
}

/// A listener at a home's daemon socket, counting who connects: each is
/// let go at once, so a `yori` that asks gets no answer and carries on,
/// rather than waiting for one.
struct Daemon {
    asked: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    listening: Option<std::thread::JoinHandle<()>>,
}

impl Daemon {
    fn at(home: &Path) -> Daemon {
        std::fs::create_dir_all(home).unwrap();
        let listener = UnixListener::bind(home.join("daemon.sock")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let (asked, done) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (counting, ending) = (asked.clone(), done.clone());
        let listening = std::thread::spawn(move || {
            // Ends only once nothing is waiting: every connection counted.
            loop {
                match listener.accept() {
                    Ok(_) => _ = counting.fetch_add(1, Ordering::SeqCst),
                    Err(_) if ending.load(Ordering::SeqCst) => break,
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
        });
        Daemon { asked, done, listening: Some(listening) }
    }

    /// How many connected, once every connection made so far is counted.
    fn asked(mut self) -> usize {
        self.done.store(true, Ordering::SeqCst);
        self.listening.take().unwrap().join().unwrap();
        self.asked.load(Ordering::SeqCst)
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn this_yori() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_yori"))
}

fn os(path: PathBuf) -> OsString {
    path.into_os_string()
}

#[test]
fn trial_install_a_real_install_goes_ahead_and_lands_in_the_real_folder() {
    let t = Stand::new("real");
    let (code, said) = t.install(this_yori(), &[], &t.real().join(".local/bin"), &[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(t.real().join(".local/bin/yori").is_file(), "{said}");
}

#[test]
fn trial_install_the_install_folder_moved_alone_must_name_its_home() {
    let t = Stand::new("folder");
    let (s, real) = (t.root.display(), t.real().display().to_string());
    let wanted = format!(
        "yori: nothing installed: the install folder is {s}/bin, not ~/.local/bin, so this is a trial install, and \
         it would still touch your real setup; set YORI_HOME too, to an absolute folder of the same trial other than \
         {real}/.yori, or install with the defaults"
    );
    t.refused(this_yori(), &t.at("bin"), &[], &t.real().join(".yori"), &wanted);
}

#[test]
fn trial_install_yori_home_moved_alone_may_not_use_the_real_install_folder() {
    let t = Stand::new("home");
    let (s, real) = (t.root.display(), t.real().display().to_string());
    let wanted = format!(
        "yori: nothing installed: this is a trial install (YORI_HOME is {s}/home, not ~/.yori), but the install \
         folder ({real}/.local/bin) is the real {real}/.local/bin; give a folder of the trial instead, or unset \
         YORI_HOME to install for real"
    );
    let env = [("YORI_HOME", os(t.at("home")))];
    t.refused(this_yori(), &t.real().join(".local/bin"), &env, &t.at("home"), &wanted);
}

#[test]
fn trial_install_a_link_to_the_real_install_folder_is_the_real_one() {
    let t = Stand::new("link");
    std::fs::create_dir_all(t.real().join(".local/bin")).unwrap();
    std::os::unix::fs::symlink(t.real().join(".local/bin"), t.at("link")).unwrap();
    let (s, real) = (t.root.display(), t.real().display().to_string());
    let wanted = format!(
        "yori: nothing installed: this is a trial install (YORI_HOME is {s}/home, not ~/.yori), but the install \
         folder ({s}/link) is the real {real}/.local/bin; give a folder of the trial instead, or unset YORI_HOME to \
         install for real"
    );
    let env = [("YORI_HOME", os(t.at("home")))];
    t.refused(this_yori(), &t.at("link"), &env, &t.at("home"), &wanted);
}

#[test]
fn trial_install_a_trial_home_inside_the_real_one_is_refused() {
    let t = Stand::new("inside");
    let (s, real) = (t.root.display(), t.real().display().to_string());
    let wanted = format!(
        "yori: nothing installed: this is a trial install (the install folder is {s}/bin, not ~/.local/bin; \
         YORI_HOME is {real}/.yori/x, not ~/.yori), but YORI_HOME ({real}/.yori/x) is inside the real {real}/.yori; \
         give a folder of the trial instead"
    );
    let home = t.real().join(".yori/x");
    t.refused(this_yori(), &t.at("bin"), &[("YORI_HOME", os(home.clone()))], &home, &wanted);
}

#[test]
fn trial_install_a_relative_install_folder_is_refused() {
    let t = Stand::new("relative");
    let wanted = "yori: nothing installed: the install folder is bin, a relative folder; set it to an absolute one";
    t.refused(this_yori(), Path::new("bin"), &[], &t.real().join(".yori"), wanted);
}

#[test]
fn trial_install_a_moved_home_with_the_defaults_names_its_own_default_home() {
    let t = Stand::new("moved");
    let other = t.at("other");
    std::fs::create_dir_all(&other).unwrap();
    let (o, real) = (other.display(), t.real().display().to_string());
    let wanted = format!(
        "yori: nothing installed: HOME is {o}, not your home {real}, so this is a trial install, and it would still \
         touch your real setup; set YORI_HOME too, to an absolute folder of the same trial other than {o}/.yori, or \
         install with the defaults"
    );
    let env = [("HOME", os(other.clone()))];
    t.refused(this_yori(), &other.join(".local/bin"), &env, &other.join(".yori"), &wanted);
}

#[test]
fn trial_install_a_yori_from_before_the_check_is_refused() {
    let t = Stand::new("old");
    // Clap's usage error, as a yori that doesn't know `check-install` exits.
    let old = t.program("old/yori", "exit 2");
    let wanted = format!(
        "nothing installed: {} is a yori from before `yori check-install`, so it can't say whether it may be \
         installed here",
        old.display()
    );
    t.refused(&old, &t.at("bin"), &[("YORI_HOME", os(t.at("home")))], &t.at("home"), &wanted);
}

#[test]
fn trial_install_a_yori_that_fails_saying_nothing_isnt_a_working_one() {
    let t = Stand::new("silent");
    // As `/usr/bin/false`, or a yori that crashes, exits.
    let silent = t.program("silent/yori", "exit 1");
    let wanted = format!("not installed: {} is missing or isn't a working yori binary", silent.display());
    t.refused(&silent, &t.at("bin"), &[("YORI_HOME", os(t.at("home")))], &t.at("home"), &wanted);
}

#[test]
fn trial_install_said_real_installs_folders_outside_the_defaults() {
    let t = Stand::new("saidreal");
    let (code, said) = t.install(this_yori(), &["--real"], &t.at("bin"), &[]);
    assert_eq!(code, Some(0), "{said}");
    assert!(t.at("bin/yori").is_file(), "{said}");
    let (code, said) = t.install(this_yori(), &["--real"], Path::new("bin"), &[]);
    assert_eq!(code, Some(1), "still no relative folder: {said}");
}
