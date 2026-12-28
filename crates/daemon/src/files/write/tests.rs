//! New files uploaded where nothing is, never over what comes meanwhile,
//! and every upload ending in the folder it began in.

use super::super::tests::{leftovers, scratch};
use super::*;

/// Begin a new file at `path` and write `bytes` to it, not yet in place.
fn new_upload(path: &str, home: &Path, bytes: &[u8]) -> Upload {
    let mut up = begin_new(path, home).unwrap();
    up.file.write_all(bytes).unwrap();
    up
}

fn already_exists<T>(done: Result<T>) -> bool {
    done.err().is_some_and(|e| e.is::<AlreadyExists>())
}

#[test]
fn a_new_file_is_put_where_nothing_is_under_its_one_name() {
    let dir = scratch();
    let file = finish(new_upload("new.txt", &dir, b"new")).unwrap();
    assert_eq!((file.size, file.mode), (3, NEW_FILE_MODE));
    assert_eq!(std::fs::read(dir.join("new.txt")).unwrap(), b"new");
    assert_eq!(std::fs::metadata(dir.join("new.txt")).unwrap().nlink(), 1, "the temporary name is gone");
    assert_eq!(leftovers(&dir), ["new.txt"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_file_is_refused_at_once_where_anything_is_a_symlink_that_leads_nowhere_too() {
    let dir = scratch();
    std::fs::write(dir.join("there"), b"there").unwrap();
    std::fs::create_dir(dir.join("folder")).unwrap();
    std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
    for name in ["there", "folder", "dangling"] {
        assert!(already_exists(begin_new(name, &dir)), "{name}");
    }
    assert_eq!(leftovers(&dir), ["dangling", "folder", "there"], "nothing was made");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_new_file_never_replaces_what_came_while_it_was_uploaded() {
    let dir = scratch();
    let (file, link) = (new_upload("file", &dir, b"mine"), new_upload("link", &dir, b"mine"));
    std::fs::write(dir.join("file"), b"theirs").unwrap();
    std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("link")).unwrap();
    assert!(already_exists(finish(file)));
    assert!(already_exists(finish(link)));
    assert_eq!(std::fs::read(dir.join("file")).unwrap(), b"theirs");
    assert!(!dir.join("nowhere").exists(), "never written through the symlink");
    assert_eq!(leftovers(&dir), ["file", "link"], "no temporary file is left");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The folder an upload began in is swapped for a symlink before it ends:
/// it ends in the folder it began in, not where the symlink leads.
#[test]
fn an_upload_ends_in_the_folder_it_began_in_whatever_its_path_leads_to_by_then() {
    let dir = scratch();
    for name in ["folder", "elsewhere"] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }
    let new = new_upload("folder/new", &dir, b"new");
    let mut replaced = begin_write("folder/replaced", &dir, None).unwrap();
    replaced.file.write_all(b"replaced").unwrap();
    std::fs::rename(dir.join("folder"), dir.join("moved")).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("folder")).unwrap();
    finish(new).unwrap();
    finish(replaced).unwrap();
    assert_eq!(leftovers(&dir.join("elsewhere")), Vec::<String>::new());
    assert_eq!(leftovers(&dir.join("moved")), ["new", "replaced"]);
    std::fs::remove_dir_all(&dir).unwrap();
}
