//! Creating, renaming and deleting in one step: nothing replaced, no
//! symlink followed as the last part, nothing done that can't be told, and
//! no home ever deleted.

use super::super::tests::{leftovers, scratch};
use super::*;
use crate::files::NotThere;
use std::os::unix::fs::{PermissionsExt as _, symlink};

/// Homes `user` and nothing for the daemon.
fn at_home(user: &Path) -> Homes {
    Homes { user: user.to_path_buf(), daemon: None }
}

fn already_exists<T>(done: Result<T>) -> bool {
    done.err().is_some_and(|e| e.is::<AlreadyExists>())
}

/// `dir` with a user's home `home` in it, holding one file.
fn with_a_home() -> (PathBuf, PathBuf) {
    let dir = scratch();
    let home = dir.join("people/kai");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("kept"), b"kept").unwrap();
    (dir, home)
}

#[test]
fn a_file_or_a_folder_is_made_only_where_nothing_is() {
    let dir = scratch();
    symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
    let file = create_file("file", &dir).unwrap();
    assert_eq!((file.size, file.path), (0, dir.join("file").display().to_string()));
    assert_eq!(create_folder("folder", &dir).unwrap(), dir.join("folder").display().to_string());
    for name in ["file", "folder", "dangling"] {
        assert!(already_exists(create_file(name, &dir)), "a file at {name}");
        assert!(already_exists(create_folder(name, &dir)), "a folder at {name}");
    }
    assert!(!dir.join("nowhere").exists(), "never made through the symlink");
    assert!(create_folder("missing/folder", &dir).unwrap_err().is::<NotThere>());
    assert_eq!(leftovers(&dir), ["dangling", "file", "folder"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_and_its_missing_parents_get_the_mode_a_folder_alone_does() {
    let dir = scratch();
    create_folder("alone", &dir).unwrap();
    let mode = |name: &str| std::fs::metadata(dir.join(name)).unwrap().permissions().mode() & 0o7777;
    let deepest = create_folder_and_parents("a/b/c", &dir).unwrap();
    assert_eq!(deepest, dir.join("a/b/c").display().to_string());
    assert_eq!(["a", "a/b", "a/b/c"].map(mode), [mode("alone"); 3]);
    assert_eq!(create_folder_and_parents("a/b", &dir).unwrap(), dir.join("a/b").display().to_string(), "there already");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_with_its_parents_is_refused_where_something_else_is() {
    let dir = scratch();
    std::fs::write(dir.join("file"), b"").unwrap();
    symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
    assert!(already_exists(create_folder_and_parents("file", &dir)));
    assert!(already_exists(create_folder_and_parents("dangling", &dir)));
    assert!(already_exists(create_folder_and_parents("dangling/inside", &dir)));
    assert!(create_folder_and_parents("file/inside", &dir).is_err());
    assert!(create_folder_and_parents("missing/../folder", &dir).is_err());
    assert_eq!(leftovers(&dir), ["dangling", "file"], "nothing was made");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_rename_never_replaces_anything_a_symlink_that_leads_nowhere_included() {
    let dir = scratch();
    for name in ["from", "file"] {
        std::fs::write(dir.join(name), name).unwrap();
    }
    std::fs::create_dir(dir.join("folder")).unwrap();
    symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
    for name in ["file", "folder", "dangling"] {
        assert!(already_exists(rename_path("from", name, &dir)), "over {name}");
    }
    assert_eq!(std::fs::read(dir.join("file")).unwrap(), b"file");
    assert_eq!(std::fs::read_link(dir.join("dangling")).unwrap(), dir.join("nowhere"));
    assert!(rename_path("missing", "to", &dir).unwrap_err().is::<NotThere>());
    assert_eq!(rename_path("from", "folder/to", &dir).unwrap(), dir.join("folder/to").display().to_string());
    assert_eq!(leftovers(&dir), ["dangling", "file", "folder"]);
    assert_eq!(std::fs::read(dir.join("folder/to")).unwrap(), b"from");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn renaming_a_symlink_renames_it_and_not_what_it_leads_to() {
    let dir = scratch();
    std::fs::create_dir(dir.join("folder")).unwrap();
    symlink(dir.join("folder"), dir.join("link")).unwrap();
    symlink(dir.join("nowhere"), dir.join("dangling")).unwrap();
    rename_path("link", "renamed", &dir).unwrap();
    rename_path("dangling", "still-dangling", &dir).unwrap();
    assert_eq!(leftovers(&dir), ["folder", "renamed", "still-dangling"]);
    assert_eq!(std::fs::read_link(dir.join("renamed")).unwrap(), dir.join("folder"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_path_whose_last_part_is_no_name_is_refused_and_nothing_is_touched() {
    let dir = scratch();
    std::fs::create_dir(dir.join("folder")).unwrap();
    std::fs::write(dir.join("folder/kept"), b"").unwrap();
    for path in ["folder/.", "folder/./", "folder/..", ".", "..", "/", "//"] {
        // Not with everything in it: were this to fail, `..` and `/` are real.
        let refused = delete_path(path, &at_home(&dir), false).unwrap_err().to_string();
        assert!(refused.contains("doesn't name a file or folder"), "deleting {path}: {refused}");
        assert!(create_file(path, &dir).is_err(), "a file at {path}");
        assert!(create_folder(path, &dir).is_err(), "a folder at {path}");
        assert!(create_folder_and_parents(path, &dir).is_err(), "a folder and its parents at {path}");
        assert!(rename_path(path, "to", &dir).is_err(), "from {path}");
        assert!(rename_path("folder", path, &dir).is_err(), "to {path}");
    }
    assert!(delete_path("folder/.", &at_home(&dir), true).is_err());
    assert_eq!(leftovers(&dir), ["folder"]);
    assert_eq!(leftovers(&dir.join("folder")), ["kept"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The answer says the path with every symlink followed, which the path
/// asked for may be fine without.
#[cfg(target_os = "linux")] // The Mac's file systems hold UTF-8 names alone.
#[test]
fn nothing_is_done_whose_path_couldnt_be_told() {
    use std::os::unix::ffi::OsStrExt as _;
    let dir = scratch();
    let untold = dir.join(std::ffi::OsStr::from_bytes(b"not-\xff-utf8"));
    std::fs::create_dir(&untold).unwrap();
    symlink(&untold, dir.join("link")).unwrap();
    std::fs::write(dir.join("from"), b"").unwrap();
    assert!(create_file("link/made", &dir).is_err());
    assert!(create_folder("link/made", &dir).is_err());
    assert!(create_folder_and_parents("link/made/deep", &dir).is_err());
    assert!(rename_path("from", "link/made", &dir).is_err());
    assert_eq!(leftovers(&untold), Vec::<String>::new());
    assert!(dir.join("from").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn deleting_takes_the_entry_itself_and_a_folder_with_things_in_it_only_if_asked() {
    let dir = scratch();
    let homes = at_home(&dir.join("nobody"));
    let at = |name: &str| dir.join(name).display().to_string();
    std::fs::create_dir_all(dir.join("full/inside")).unwrap();
    std::fs::create_dir(dir.join("empty")).unwrap();
    std::fs::write(dir.join("file"), b"").unwrap();
    symlink(dir.join("full"), dir.join("link")).unwrap();
    assert!(delete_path(&at("full"), &homes, false).unwrap_err().is::<NotEmpty>());
    assert!(delete_path(&at("missing"), &homes, true).unwrap_err().is::<NotThere>());
    // Recursive or not, a symlink to a folder is only a symlink.
    delete_path(&at("link"), &homes, true).unwrap();
    delete_path(&at("file"), &homes, true).unwrap();
    delete_path(&at("empty"), &homes, false).unwrap();
    assert_eq!(leftovers(&dir), ["full"]);
    assert_eq!(leftovers(&dir.join("full")), ["inside"]);
    delete_path(&at("full"), &homes, true).unwrap();
    assert_eq!(leftovers(&dir), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn neither_the_home_nor_a_folder_it_is_in_is_deleted_and_nothing_in_it_is_touched() {
    let (dir, home) = with_a_home();
    symlink(&dir, dir.join("round")).unwrap();
    let paths = [
        home.display().to_string(),
        format!("{}/", home.display()),
        dir.join("people").display().to_string(),
        dir.display().to_string(),
        "../kai".to_string(),
        "../../people".to_string(),
        // Another way there, through a symlink.
        dir.join("round/people").display().to_string(),
    ];
    for path in paths {
        for recursive in [true, false] {
            let refused = delete_path(&path, &at_home(&home), recursive).unwrap_err().to_string();
            assert!(refused.contains("refusing to delete"), "{path}: {refused}");
        }
    }
    assert_eq!(std::fs::read(home.join("kept")).unwrap(), b"kept");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `$HOME` a symlink: neither it, nor the folder it leads to, nor a folder
/// either is in.
#[test]
fn a_home_that_is_a_symlink_is_kept_both_as_itself_and_where_it_leads() {
    let (dir, real) = with_a_home();
    let links = dir.join("links");
    std::fs::create_dir(&links).unwrap();
    symlink(&real, links.join("home")).unwrap();
    let homes = at_home(&links.join("home"));
    for path in [&real, &dir.join("people"), &links, &links.join("home")] {
        let refused = delete_path(&path.display().to_string(), &homes, true).unwrap_err().to_string();
        assert!(refused.contains("refusing to delete"), "{}: {refused}", path.display());
    }
    assert_eq!(std::fs::read(links.join("home/kept")).unwrap(), b"kept");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_daemons_own_home_is_kept_too_and_what_is_beside_it_isnt() {
    let (dir, home) = with_a_home();
    let daemon = dir.join("state/yori");
    std::fs::create_dir_all(&daemon).unwrap();
    std::fs::create_dir(dir.join("state/other")).unwrap();
    let homes = Homes { user: home.clone(), daemon: Some(daemon.clone()) };
    for path in [&daemon, &dir.join("state")] {
        let refused = delete_path(&path.display().to_string(), &homes, true).unwrap_err().to_string();
        assert!(refused.contains("refusing to delete"), "{}: {refused}", path.display());
    }
    assert!(daemon.exists());
    delete_path(&dir.join("state/other").display().to_string(), &homes, true).unwrap();
    delete_path("kept", &homes, false).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
