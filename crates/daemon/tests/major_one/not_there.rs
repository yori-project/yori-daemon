//! Nothing at a path a listing or a read named is told as a value, with
//! the path, to an Owner of the machine whose client listed `not-there`:
//! a path that never was, one removed, one under a removed folder, a
//! symlink that leads nowhere, and a relative path joined to home. Without
//! the capability it is the daemon's words; a member is refused as a
//! member whatever the path; and whatever else stops a listing or a read
//! (something else at the path, a file on the way, a symlink loop, no
//! permission, a path refused before it is looked for), nothing at a path
//! that isn't UTF-8, and every other request that finds nothing at its
//! path, is words too.

use super::{Grant, LetIn, One, Scratch};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_daemon::{Config, Daemon, Launch, version};
use yori_proto::{ClientMsg, PinEdit, Refusal, Replace, ServerMsg, capability};

const READING: [&str; 2] = [capability::SESSIONS, capability::NOT_THERE];

/// A request, given its id.
type Ask = Box<dyn FnOnce(u64) -> ClientMsg>;

/// A daemon whose user's home, where relative paths start, is the folder
/// `user` in the scratch home: the daemon, and that folder.
pub(super) async fn daemon_with_a_user(home: &Scratch) -> (Arc<Daemon>, PathBuf) {
    daemon_with_a_user_called(home, OsStr::new("user")).await
}

/// As [`daemon_with_a_user`], the user's home called `name`.
async fn daemon_with_a_user_called(home: &Scratch, name: &OsStr) -> (Arc<Daemon>, PathBuf) {
    let user = home.0.join(name);
    std::fs::create_dir(&user).unwrap();
    let mut config = Config::new(Some(home.0.clone()), None, version::info("not-there"), Launch::InProcess, Vec::new());
    config.any_port = true;
    config.places.home = user.clone();
    (Daemon::start(config).await.unwrap(), user)
}

/// A listing and a read of `path`.
fn listing_and_read(path: &str) -> [Ask; 2] {
    let (list, read) = (path.to_string(), path.to_string());
    [Box::new(|id| ClientMsg::ListFolder { id, path: list }), Box::new(|id| ClientMsg::ReadFile { id, path: read })]
}

fn not_there(path: &Path) -> Refusal {
    Refusal::NotThere { path: path.display().to_string() }
}

#[tokio::test]
async fn nothing_at_a_path_is_told_as_a_value_with_where_the_daemon_found_nothing() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &READING).await;
    let gone = user.join("gone");
    std::fs::create_dir(&gone).unwrap();
    std::fs::remove_dir(&gone).unwrap();
    std::os::unix::fs::symlink(user.join("nowhere"), user.join("link")).unwrap();
    let cases = [
        ("a path that never was", user.join("never").display().to_string(), user.join("never")),
        ("a removed folder", gone.display().to_string(), gone.clone()),
        ("under a removed folder", gone.join("inside").display().to_string(), gone.join("inside")),
        ("a symlink that leads nowhere", user.join("link").display().to_string(), user.join("link")),
        ("a relative path", "never".to_string(), user.join("never")),
    ];
    for (what, asked, found) in cases {
        for msg in listing_and_read(&asked) {
            let answer = kai.ask(msg).await;
            assert!(
                matches!(&answer, ServerMsg::Refused { refusal, .. } if *refusal == not_there(&found)),
                "{what}: {answer:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_client_that_doesnt_list_not_there_is_told_it_in_the_daemons_words() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let mut kai = One::owner(&daemon).await;
    let never = user.join("never");
    for msg in listing_and_read(&never.display().to_string()) {
        let answer = kai.ask(msg).await;
        let words = format!("there is nothing at {}", never.display());
        assert!(matches!(&answer, ServerMsg::Error { message, .. } if *message == words), "{answer:?}");
    }
}

#[tokio::test]
async fn a_member_listing_not_there_is_refused_as_a_member_whatever_the_path() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let mut bob = One::let_in_listing(&daemon, LetIn::Granted(Grant::sessions([])), 1 << 20, &READING).await;
    for msg in listing_and_read(&user.join("never").display().to_string()) {
        let answer = bob.ask(msg).await;
        assert!(matches!(&answer, ServerMsg::Error { message, .. } if message.contains("owner")), "{answer:?}");
    }
}

#[tokio::test]
async fn whatever_else_stops_a_listing_or_a_read_is_the_daemons_words() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &READING).await;
    std::fs::write(user.join("file"), "x").unwrap();
    std::fs::create_dir(user.join("folder")).unwrap();
    std::os::unix::fs::symlink(user.join("loop"), user.join("loop")).unwrap();
    let path = |name: &str| user.join(name).display().to_string();
    let mut cases = vec![
        ("a file listed", vec![Box::new(|id| ClientMsg::ListFolder { id, path: path("file") }) as Box<_>]),
        ("a folder read", vec![Box::new(|id| ClientMsg::ReadFile { id, path: path("folder") }) as Box<_>]),
        ("a file on the way", listing_and_read(&path("file/inside")).into()),
        ("a symlink loop", listing_and_read(&path("loop")).into()),
        ("a path too long", listing_and_read(&format!("/{}", "a".repeat(5000))).into()),
        ("a path with a NUL", listing_and_read("a\0b").into()),
        ("no path", listing_and_read("").into()),
    ];
    // Root reads any folder, so only another user has one it can't.
    // SAFETY: geteuid can't fail and has no memory effects.
    if unsafe { libc::geteuid() } != 0 {
        let locked = user.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("inside"), "x").unwrap();
        std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        cases.push(("no permission", listing_and_read(&locked.join("inside").display().to_string()).into()));
        let listed = locked.display().to_string();
        cases.push(("a folder it can't list", vec![Box::new(move |id| ClientMsg::ListFolder { id, path: listed })]));
    }
    for (what, msgs) in cases {
        for msg in msgs {
            let answer = kai.ask(msg).await;
            assert!(matches!(answer, ServerMsg::Error { .. }), "{what}: {answer:?}");
        }
    }
    let locked = user.join("locked");
    if locked.exists() {
        std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
}

#[tokio::test]
async fn nothing_at_a_path_that_isnt_utf8_is_the_daemons_words_never_a_path_said_inexactly() {
    let home = Scratch::new();
    // A request's path is UTF-8; one relative to a home whose name isn't
    // becomes a path that isn't.
    let (daemon, _) = daemon_with_a_user_called(&home, OsStr::from_bytes(b"caf\xe9")).await;
    let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &READING).await;
    for msg in listing_and_read("never") {
        let answer = kai.ask(msg).await;
        assert!(matches!(&answer, ServerMsg::Error { message, .. } if message.contains("nothing at")), "{answer:?}");
    }
}

#[tokio::test]
async fn every_other_request_that_finds_nothing_at_its_path_is_the_daemons_words() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &READING).await;
    let never = user.join("never");
    let (write, edit, pin) =
        (never.join("new").display().to_string(), never.display().to_string(), never.display().to_string());
    let edits = vec![Replace { old: "a".into(), new: "b".into() }];
    let requests: [(&str, Ask); 3] = [
        (
            "a write into a folder that isn't there",
            Box::new(|id| ClientMsg::WriteFile { id, path: write, size: 1, unchanged: None }),
        ),
        (
            "an edit of a file that isn't there",
            Box::new(|id| ClientMsg::EditFile { id, path: edit, edits, unchanged: None }),
        ),
        (
            "a pin of a folder that isn't there",
            Box::new(|id| ClientMsg::EditPins { id, edit: PinEdit::Pin { pin: 1, path: pin, before: None } }),
        ),
    ];
    for (what, msg) in requests {
        let answer = kai.ask(msg).await;
        assert!(
            matches!(&answer, ServerMsg::Error { message, .. } if message.contains("nothing at")),
            "{what}: {answer:?}"
        );
    }
}
