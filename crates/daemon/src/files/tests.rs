//! The files' tests: paths resolved and checked, reads, listings, atomic
//! writes and edits with their stamps, and puts and their folders.

use super::write::occurrences;
use super::*;
use anyhow::Result;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use yori_proto::{EntryKind, FileInfo, MAX_NAME, MAX_PATH, MAX_WRITE, Replace, Stamp};

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yori-files-{}", random_hex()));
    std::fs::create_dir(&dir).unwrap();
    // Resolved, as the answers are: the Mac's temporary folder is
    // under /var, a link to /private/var.
    std::fs::canonicalize(&dir).unwrap()
}

fn write(path: &str, home: &Path, bytes: &[u8], unchanged: Option<Stamp>) -> Result<FileInfo> {
    let mut up = begin_write(path, home, bytes.len() as u64, unchanged)?;
    up.file.write_all(bytes)?;
    finish(up)
}

fn leftovers(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn paths_are_absolute_or_from_home_and_checked() {
    let home = Path::new("/home/kai");
    assert_eq!(resolve("notes.md", home).unwrap(), Path::new("/home/kai/notes.md"));
    assert_eq!(resolve("/etc/hosts", home).unwrap(), Path::new("/etc/hosts"));
    assert!(resolve("", home).unwrap_err().to_string().contains("no path"));
    assert!(resolve("a\0b", home).unwrap_err().to_string().contains("NUL"));
    assert!(resolve(&"a".repeat(MAX_PATH + 1), home).unwrap_err().to_string().contains("longer than"));
    assert!(resolve(&"a".repeat(MAX_PATH), home).is_ok());
}

#[test]
fn a_write_replaces_the_file_atomically_keeping_its_mode_and_leaves_nothing_behind() {
    let dir = scratch();
    let home = dir.as_path();
    let first = write("notes.md", home, b"one\n", None).unwrap();
    assert_eq!(first.mode, NEW_FILE_MODE);
    assert_eq!(first.path, dir.join("notes.md").to_string_lossy());
    std::fs::set_permissions(dir.join("notes.md"), std::fs::Permissions::from_mode(0o640)).unwrap();
    let second = write("notes.md", home, b"two\n", None).unwrap();
    assert_eq!(second.mode, 0o640, "an existing file keeps its mode");
    assert_eq!(std::fs::read(dir.join("notes.md")).unwrap(), b"two\n");
    assert_eq!(leftovers(&dir), ["notes.md"], "no temporary file is left");
    // Cancelled: the file is as it was, and the temporary one goes.
    let mut up = begin_write("notes.md", home, 5, None).unwrap();
    up.file.write_all(b"thr").unwrap();
    drop(up);
    assert_eq!(std::fs::read(dir.join("notes.md")).unwrap(), b"two\n");
    assert_eq!(leftovers(&dir), ["notes.md"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_write_only_if_unchanged_is_refused_once_the_file_changed_and_changes_nothing() {
    let dir = scratch();
    let home = dir.as_path();
    let seen = write("a.txt", home, b"mine", None).unwrap().stamp();
    // Someone else writes it meanwhile (another size, so the stamp differs).
    write("a.txt", home, b"theirs!", None).unwrap();
    let e = write("a.txt", home, b"stale", Some(seen)).unwrap_err().to_string();
    assert!(e.contains("changed since it was read"), "{e}");
    assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"theirs!");
    // A file removed since is a change too.
    std::fs::remove_file(dir.join("a.txt")).unwrap();
    assert!(write("a.txt", home, b"x", Some(seen)).is_err());
    assert!(!dir.join("a.txt").exists());
    assert_eq!(leftovers(&dir), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_write_through_a_symlink_replaces_what_it_leads_to_and_keeps_the_link() {
    let dir = scratch();
    let home = dir.as_path();
    std::fs::write(dir.join("real.txt"), b"old").unwrap();
    std::os::unix::fs::symlink(dir.join("real.txt"), dir.join("link.txt")).unwrap();
    let w = write("link.txt", home, b"new", None).unwrap();
    assert_eq!(w.path, dir.join("real.txt").to_string_lossy(), "the answer names what it wrote");
    assert!(std::fs::symlink_metadata(dir.join("link.txt")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(dir.join("real.txt")).unwrap(), b"new");
    // `..` is what the file system says; the answer is resolved.
    std::fs::create_dir(dir.join("sub")).unwrap();
    let (_, info) = open_read("sub/../real.txt", home).unwrap();
    assert_eq!(info.path, dir.join("real.txt").to_string_lossy());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn writes_into_what_isnt_a_folder_or_onto_a_folder_are_refused() {
    let dir = scratch();
    let home = dir.as_path();
    std::fs::create_dir(dir.join("sub")).unwrap();
    assert!(write("sub", home, b"x", None).unwrap_err().to_string().contains("is a folder"));
    assert!(write("nope/a.txt", home, b"x", None).unwrap_err().to_string().contains("nothing at"));
    assert!(begin_write("big", home, MAX_WRITE + 1, None).err().unwrap().to_string().contains("too big"));
    assert!(open_read("sub", home).unwrap_err().to_string().contains("list it instead"));
    assert!(open_read("missing", home).unwrap_err().to_string().contains("there is nothing at"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_old_text_is_found_in_linear_time_overlapping_places_counted_and_at_most_two() {
    assert_eq!(occurrences(b"aaa", b"aa"), [0, 1], "overlapping places count");
    assert_eq!(occurrences(b"abcabcabc", b"abc"), [0, 3], "two are enough");
    assert_eq!(occurrences(b"xyz", b"q"), Vec::<usize>::new());
    assert_eq!(occurrences(b"ab", b"abc"), Vec::<usize>::new());
    assert_eq!(occurrences(b"ab", b""), Vec::<usize>::new());
    // The case a compare at every place makes slow (n times m): 8 MiB,
    // the largest file an edit takes, and a 1 MiB old text found nowhere.
    let file = vec![b'a'; MAX_WRITE as usize];
    let mut old = vec![b'a'; 1 << 20];
    old.push(b'b');
    let started = std::time::Instant::now();
    assert!(occurrences(&file, &old).is_empty());
    let took = started.elapsed();
    // A compare at every place would take hours, so this bound has room
    // for a loaded machine and still tells the two apart.
    assert!(took < std::time::Duration::from_secs(30), "took {took:?}");
}

#[test]
fn edits_apply_in_order_each_exactly_once_or_none_at_all() {
    let dir = scratch();
    let home = dir.as_path();
    write("main.rs", home, b"fn main() {\n    hello();\n}\n", None).unwrap();
    let edits = [
        Replace { old: "hello".into(), new: "greet".into() },
        // Against the text the edit before it left.
        Replace { old: "greet();".into(), new: "greet(\"kai\");".into() },
    ];
    let done = edit("main.rs", home, &edits, None).unwrap();
    assert_eq!(std::fs::read(dir.join("main.rs")).unwrap(), b"fn main() {\n    greet(\"kai\");\n}\n");
    // One that fails refuses them all: nothing changes.
    let bad = [Replace { old: "main".into(), new: "start".into() }, Replace { old: "absent".into(), new: "x".into() }];
    let e = edit("main.rs", home, &bad, None).unwrap_err().to_string();
    assert!(e.contains("edit 2") && e.contains("isn't in"), "{e}");
    let twice = [Replace { old: "e".into(), new: "E".into() }];
    let e = edit("main.rs", home, &twice, None).unwrap_err().to_string();
    assert!(e.contains("more than once") && e.contains("not once"), "{e}");
    assert_eq!(occurrences(b"aaaa", b"a"), [0, 1], "it stops counting at two");
    assert!(edit("main.rs", home, &[Replace { old: "".into(), new: "x".into() }], None).is_err());
    assert_eq!(std::fs::read(dir.join("main.rs")).unwrap(), b"fn main() {\n    greet(\"kai\");\n}\n");
    // Only if unchanged: a stale stamp is refused.
    let stale = Stamp { size: done.size + 1, ..done.stamp() };
    assert!(edit("main.rs", home, &edits[..1], Some(stale)).unwrap_err().to_string().contains("changed since"));
    assert_eq!(leftovers(&dir), ["main.rs"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_listing_has_hidden_files_kinds_and_links_by_name() {
    let dir = scratch();
    let home = dir.as_path();
    std::fs::write(dir.join("b.txt"), b"12345").unwrap();
    std::fs::write(dir.join(".hidden"), b"").unwrap();
    std::fs::create_dir(dir.join("a")).unwrap();
    std::os::unix::fs::symlink(dir.join("b.txt"), dir.join("c")).unwrap();
    std::os::unix::fs::symlink(dir.join("gone"), dir.join("d")).unwrap();
    let (folder, entries, cut) = list(&dir.to_string_lossy(), home).unwrap();
    assert_eq!(folder, real(&dir).unwrap().to_string_lossy());
    assert!(!cut);
    let seen: Vec<(&str, EntryKind, u64, bool)> =
        entries.iter().map(|e| (e.name.as_str(), e.kind, e.size, e.link)).collect();
    assert_eq!(seen[0].0, ".hidden");
    assert_eq!(seen[2], ("b.txt", EntryKind::File, 5, false));
    assert_eq!(seen[3], ("c", EntryKind::File, 5, true));
    assert_eq!(seen[4], ("d", EntryKind::Other, 0, true));
    assert_eq!(seen[1].1, EntryKind::Folder);
    assert!(list("b.txt", home).unwrap_err().to_string().contains("isn't a folder"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_put_goes_in_a_private_folder_never_over_a_file_and_the_folder_goes_with_the_terminal() {
    let base = scratch();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    let folder = put_folder(&base, 0x9e37_79b9_7f4a_7c15).unwrap().path;
    assert!(folder.ends_with(format!("yori-{}/put/9e3779b97f4a7c15", uid())));
    for f in [base.join(format!("yori-{}", uid())), base.join(format!("yori-{}/put", uid())), folder.clone()] {
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o700, "{}", f.display());
    }
    let put = |name: &str, bytes: &[u8]| {
        let mut up = begin_put(put_folder(&base, 0x9e37_79b9_7f4a_7c15).unwrap(), name).unwrap();
        up.file.write_all(bytes).unwrap();
        finish(up).unwrap()
    };
    let one = put("shot.png", b"1");
    let two = put("shot.png", b"2");
    assert_eq!(one.path, folder.join("shot.png").to_string_lossy());
    assert_eq!(two.path, folder.join("shot-2.png").to_string_lossy(), "the first is kept");
    assert_eq!(one.mode, 0o600, "a put file is private");
    assert_eq!(std::fs::read(folder.join("shot.png")).unwrap(), b"1");
    assert_eq!(leftovers(&folder), ["shot-2.png", "shot.png"]);
    for bad in ["", ".", "..", "a/b", "a\0", "a\nb", "\x1b[2Jshot.png", "a\x7f", "\t"] {
        assert!(check_name(bad).is_err(), "{bad:?}");
    }
    assert!(check_name(&"a".repeat(MAX_NAME + 1)).is_err());
    // A loose folder of ours is made private again; a symlink is refused.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    put_folder(&base, 0x9e37_79b9_7f4a_7c15).unwrap();
    assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
    let other = base.join(format!("yori-{}/put/0000000000000002", uid()));
    std::os::unix::fs::symlink(&base, &other).unwrap();
    assert!(put_folder(&base, 2).unwrap_err().to_string().contains("isn't a folder"));
    remove_put_folder(&base, 2);
    assert!(base.exists(), "removing a symlinked folder removes the link, not what it leads to");
    remove_put_folder(&base, 0x9e37_79b9_7f4a_7c15);
    assert!(!folder.exists());
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn removing_a_put_folder_never_follows_a_symlink_on_the_way_down() {
    // `yori-<uid>` is a symlink to someone's folder holding
    // `put/<id>/precious`: removing terminal <id>'s folder leaves it.
    let base = scratch();
    let victim = scratch();
    let id = 0x0123_4567_89ab_cdef;
    let held = victim.join(format!("put/{id:016x}"));
    std::fs::create_dir_all(&held).unwrap();
    std::fs::write(held.join("precious"), b"keep me").unwrap();
    std::os::unix::fs::symlink(&victim, base.join(format!("yori-{}", uid()))).unwrap();
    remove_put_folder(&base, id);
    assert_eq!(std::fs::read(held.join("precious")).unwrap(), b"keep me");
    // A symlinked `put` too.
    std::fs::remove_file(base.join(format!("yori-{}", uid()))).unwrap();
    std::fs::create_dir(base.join(format!("yori-{}", uid()))).unwrap();
    std::os::unix::fs::symlink(victim.join("put"), base.join(format!("yori-{}/put", uid()))).unwrap();
    remove_put_folder(&base, id);
    assert_eq!(std::fs::read(held.join("precious")).unwrap(), b"keep me");
    // And nothing is made on the way.
    let empty = scratch();
    remove_put_folder(&empty, id);
    assert_eq!(leftovers(&empty), Vec::<String>::new());
    for d in [base, victim, empty] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

/// A bounded race, all in scratch folders of this user's: a thread keeps
/// swapping `<base>/yori-<uid>` for a symlink to a victim's folder and
/// back (as anyone who may rename entries in the base could), while
/// `attempt` runs `tries` times against the base. Before each try the
/// put folder `<base>/yori-<uid>/put/<id>/` and the victim's `put/<id>/`
/// each hold the same 100 files; the number of tries after which the
/// victim's folder doesn't (a file of its removed, or one put there).
fn escapes_while_swapped(tries: usize, mut attempt: impl FnMut(&Path, u64)) -> usize {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::time::{Duration, Instant};
    const FILES: usize = 100;
    let spin = |micros: u64| {
        let from = Instant::now();
        while from.elapsed() < Duration::from_micros(micros) {
            std::hint::spin_loop();
        }
    };
    let (base, victim) = (scratch(), scratch());
    // A base nobody else may write to: the swapping is the threat here.
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    let id = 0x0123_4567_89ab_cdefu64;
    let ours = base.join(format!("yori-{}", uid()));
    let mine = ours.join(format!("put/{id:016x}"));
    let held = victim.join(format!("put/{id:016x}"));
    // `paused`: the test thread wants the folders as they really are;
    // `idle`: the swapper has put them back and is waiting.
    let (stop, paused, idle) =
        (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
    let swapper = {
        let (stop, paused, idle, ours, victim) =
            (stop.clone(), paused.clone(), idle.clone(), ours.clone(), victim.clone());
        let hidden = base.join(".hidden");
        std::thread::spawn(move || {
            // Bounded whatever happens to the test thread.
            for n in 0..20_000_000u64 {
                if stop.load(SeqCst) {
                    break;
                }
                idle.store(false, SeqCst);
                if paused.load(SeqCst) {
                    idle.store(true, SeqCst);
                    while paused.load(SeqCst) && !stop.load(SeqCst) {
                        std::hint::spin_loop();
                    }
                    continue;
                }
                if std::fs::rename(&ours, &hidden).is_ok() {
                    let _ = std::os::unix::fs::symlink(&victim, &ours);
                    spin(n % 23);
                    let _ = std::fs::remove_file(&ours);
                    // A put may have made `yori-<uid>` afresh while it was
                    // missing: that one goes, and ours comes back.
                    if std::fs::rename(&hidden, &ours).is_err() {
                        let _ = std::fs::remove_dir_all(&ours);
                        let _ = std::fs::rename(&hidden, &ours);
                    }
                }
                spin(n % 17);
            }
        })
    };
    // The swapping stops however this ends, a failed check included.
    struct Stop(Arc<AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }
    let _stop = Stop(stop.clone());
    let pause = || {
        paused.store(true, SeqCst);
        let from = Instant::now();
        while !idle.load(SeqCst) {
            assert!(from.elapsed() < Duration::from_secs(10), "the swapping thread stopped answering");
            std::hint::spin_loop();
        }
    };
    let mut escapes = 0;
    for i in 0..tries {
        pause();
        // The same names in both, so a removal that strays finds them.
        let _ = std::fs::remove_dir_all(&held);
        for folder in [&mine, &held] {
            std::fs::create_dir_all(folder).unwrap();
            for n in 0..FILES {
                std::fs::write(folder.join(format!("f{n}")), b"x").unwrap();
            }
        }
        // Private, as a put makes them (whatever the umask).
        for folder in [&ours, &ours.join("put"), &mine, &victim, &victim.join("put"), &held] {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        paused.store(false, SeqCst);
        // Begun at a different moment of the swapping each time.
        spin((i as u64 * 7) % 31);
        attempt(&base, id);
        pause();
        if leftovers(&held).len() != FILES {
            escapes += 1;
        }
    }
    stop.store(true, SeqCst);
    swapper.join().unwrap();
    for d in [base, victim] {
        std::fs::remove_dir_all(d).unwrap();
    }
    escapes
}

#[test]
#[ignore = "minutes on macOS: `just slow-tests`, run in the soak"]
fn removing_a_put_folder_never_reaches_a_folder_swapped_in_meanwhile() {
    let escapes = escapes_while_swapped(2000, remove_put_folder);
    assert_eq!(escapes, 0, "files removed from a folder swapped in, in {escapes} of 2000 tries");
}

#[test]
#[ignore = "minutes on macOS: `just slow-tests`, run in the soak"]
fn a_put_never_lands_in_a_folder_swapped_in_meanwhile() {
    let escapes = escapes_while_swapped(2000, |base, id| {
        // Refused when it meets the swapped-in symlink: that's fine.
        if let Ok(folder) = put_folder(base, id)
            && let Ok(mut up) = begin_put(folder, "x.txt")
        {
            up.file.write_all(b"put").unwrap();
            let _ = finish(up);
        }
    });
    assert_eq!(escapes, 0, "a put landed in a folder swapped in, in {escapes} of 2000 tries");
}

#[test]
fn a_base_others_may_write_to_is_refused_unless_it_is_sticky() {
    let base = scratch();
    let id = 7;
    for (mode, takes) in [(0o700, true), (0o755, true), (0o775, false), (0o777, false), (0o1777, true)] {
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(mode)).unwrap();
        let put = put_folder(&base, id);
        assert_eq!(put.is_ok(), takes, "{mode:o}: {put:?}");
        if let Err(e) = put {
            assert!(e.to_string().contains("can be written by others and isn't sticky"), "{e:#}");
        }
    }
    // Nor is a put folder under one removed.
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o777)).unwrap();
    let folder = base.join(format!("yori-{}/put/{id:016x}", uid()));
    std::fs::write(folder.join("left.txt"), b"x").unwrap();
    remove_put_folder(&base, id);
    assert!(folder.join("left.txt").exists(), "removed under a base anyone may rename in");
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    remove_put_folder(&base, id);
    assert!(!folder.exists());
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn puts_go_to_the_private_runtime_folder_when_there_is_one() {
    let private = scratch();
    std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
    let open = scratch();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tmp = Some(PathBuf::from("/var/tmp"));
    assert_eq!(put_base(Some(private.clone()), tmp.clone()), private);
    assert_eq!(put_base(Some(open.clone()), tmp.clone()), Path::new("/var/tmp"), "one others can reach isn't used");
    assert_eq!(put_base(Some(private.join("missing")), tmp.clone()), Path::new("/var/tmp"));
    assert_eq!(put_base(Some("relative".into()), None), Path::new("/tmp"));
    assert_eq!(put_base(None, None), Path::new("/tmp"));
    for d in [private, open] {
        std::fs::remove_dir_all(d).unwrap();
    }
}

#[test]
fn a_fifo_is_refused_at_once_never_waited_on() {
    let dir = scratch();
    let fifo = dir.join("pipe");
    let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path in a scratch folder.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let started = std::time::Instant::now();
    let e = open_read("pipe", &dir).unwrap_err().to_string();
    assert!(e.contains("isn't a regular file"), "{e}");
    assert!(edit("pipe", &dir, &[Replace { old: "a".into(), new: "b".into() }], None).is_err());
    assert!(write("pipe", &dir, b"x", None).unwrap_err().to_string().contains("isn't a regular file"));
    // An open that waited for a writer would never end: seconds of room
    // for a loaded machine still tell the two apart.
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "nothing waited for a writer");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_read_only_file_is_refused_and_left_as_it_is() {
    let dir = scratch();
    std::fs::write(dir.join("ro.txt"), b"fixed").unwrap();
    std::fs::set_permissions(dir.join("ro.txt"), std::fs::Permissions::from_mode(0o444)).unwrap();
    let e = write("ro.txt", &dir, b"changed", None).unwrap_err().to_string();
    assert!(e.contains("read-only"), "{e}");
    assert!(edit("ro.txt", &dir, &[Replace { old: "fixed".into(), new: "x".into() }], None).is_err());
    assert_eq!(std::fs::read(dir.join("ro.txt")).unwrap(), b"fixed");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_long_name_with_wide_characters_still_gets_a_temporary_file() {
    let dir = scratch();
    // 4-byte characters (252 bytes): cut at 64 characters, the temporary name would pass 255 bytes.
    let name = "\u{1f600}".repeat(63);
    let info = write(&name, &dir, b"x", None).unwrap();
    assert!(info.path.ends_with(&name));
    assert_eq!(leftovers(&dir), [name]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_stamp_tells_a_replaced_file_from_the_one_that_was_read() {
    let dir = scratch();
    let first = write("a.txt", &dir, b"same", None).unwrap().stamp();
    // Another file put in its place, with the same size and mtime.
    std::fs::write(dir.join("b.txt"), b"same").unwrap();
    let mtime = std::fs::metadata(dir.join("a.txt")).unwrap().modified().unwrap();
    std::fs::File::options().write(true).open(dir.join("b.txt")).unwrap().set_modified(mtime).unwrap();
    std::fs::rename(dir.join("b.txt"), dir.join("a.txt")).unwrap();
    let e = write("a.txt", &dir, b"mine", Some(first)).unwrap_err().to_string();
    assert!(e.contains("changed since it was read"), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}
