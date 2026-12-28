//! A folder removed with everything in it: however deep, never through a
//! symlink, whatever is added or goes meanwhile, and never a protected
//! folder that turns up inside.

use super::super::tests::{leftovers, scratch};
use super::*;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Deeper than most systems let one process have files open, and than a
/// path can say.
const DEEP: usize = 3_000;
/// Far less than a call for each level would take.
const SMALL_STACK: usize = 128 * 1024;

fn removed(path: &Path, protected: &Protected) -> Result<()> {
    remove_tree(&Target::at(path)?, protected)
}

fn nothing_protected() -> Protected {
    Protected::holding([])
}

/// [`DEEP`] folders, each in the one before, from `top` down, made by
/// handle: no path reaches the last.
fn dig(top: &Path) {
    std::fs::create_dir(top).unwrap();
    let mut here = super::super::target::open_folder(top).unwrap();
    for _ in 0..DEEP {
        fs::mkdirat(&here, "deeper", Mode::RWXU).unwrap();
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        here = fs::openat(&here, "deeper", flags, Mode::empty()).unwrap();
    }
}

/// How many descriptors this process has open.
#[cfg(target_os = "linux")]
fn open_descriptors() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

#[test]
fn a_tree_thousands_of_levels_deep_is_removed_on_a_small_stack() {
    let dir = scratch();
    dig(&dir.join("deep"));
    let top = dir.join("deep");
    let removing = std::thread::Builder::new().stack_size(SMALL_STACK);
    removing.spawn(move || removed(&top, &nothing_protected())).unwrap().join().unwrap().unwrap();
    assert_eq!(leftovers(&dir), Vec::<String>::new());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn going_down_a_deep_tree_holds_the_same_few_descriptors() {
    let dir = scratch();
    dig(&dir.join("deep"));
    let before = open_descriptors();
    let target = Target::at(&dir.join("deep")).unwrap();
    let protected = nothing_protected();
    let mut walk = Walk { target: &target, protected: &protected, levels: Vec::new() };
    let mut here = walk.enter(&target.folder, target.name.clone()).unwrap().unwrap();
    while let Some(name) = walk.levels.last_mut().and_then(|level| level.folders.pop()) {
        here = walk.enter(&here, name).unwrap().unwrap();
    }
    assert_eq!(walk.levels.len(), DEEP + 1, "at the bottom");
    // Other tests of this process may hold a few of their own.
    assert!(open_descriptors() < before + DEEP / 10, "{} open, {before} before", open_descriptors());
    drop(here);
    removed(&dir.join("deep"), &protected).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn symlinks_in_the_tree_go_and_what_they_lead_to_stays() {
    let dir = scratch();
    let (tree, kept) = (dir.join("tree"), dir.join("kept"));
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    std::fs::create_dir(&kept).unwrap();
    std::fs::write(kept.join("file"), b"kept").unwrap();
    symlink(&kept, tree.join("folder")).unwrap();
    symlink(kept.join("file"), tree.join("sub/file")).unwrap();
    symlink("../..", tree.join("sub/up")).unwrap();
    symlink("nowhere", tree.join("sub/dangling")).unwrap();
    removed(&tree, &nothing_protected()).unwrap();
    assert_eq!(leftovers(&dir), ["kept"]);
    assert_eq!(std::fs::read(kept.join("file")).unwrap(), b"kept");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A folder protected as the delete began is moved into the tree: the walk
/// knows it by which folder it is, and stops there.
#[test]
fn a_protected_folder_met_in_the_tree_stops_it_untouched() {
    let dir = scratch();
    let (home, tree) = (dir.join("people/kai"), dir.join("tree"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("kept"), b"kept").unwrap();
    std::fs::create_dir(&tree).unwrap();
    let protected = Protected::holding([home.as_path()]);
    std::fs::rename(&home, tree.join("moved")).unwrap();
    assert!(removed(&tree, &protected).unwrap_err().to_string().contains("refusing to delete"));
    assert_eq!(std::fs::read(tree.join("moved/kept")).unwrap(), b"kept");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A folder the walk is in is moved out of the tree: the walk doesn't go
/// back up into the folder it was moved to.
#[test]
fn a_folder_moved_out_while_the_walk_is_in_it_ends_the_walk() {
    let dir = scratch();
    let (tree, elsewhere) = (dir.join("tree"), dir.join("elsewhere"));
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::create_dir(elsewhere.join("kept")).unwrap();
    let (target, protected) = (Target::at(&tree).unwrap(), nothing_protected());
    let mut walk = Walk { target: &target, protected: &protected, levels: Vec::new() };
    let top = walk.enter(&target.folder, target.name.clone()).unwrap().unwrap();
    let sub = walk.enter(&top, "sub".into()).unwrap().unwrap();
    std::fs::rename(tree.join("sub"), elsewhere.join("sub")).unwrap();
    assert!(walk.leave(&sub).unwrap_err().to_string().contains("was moved"));
    assert_eq!(leftovers(&elsewhere), ["kept", "sub"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What was listed is gone, or something came, by the time the walk gets
/// to it.
#[test]
fn what_goes_or_comes_between_two_steps_of_the_walk_is_no_failure() {
    let dir = scratch();
    let tree = dir.join("tree");
    std::fs::create_dir_all(tree.join("gone")).unwrap();
    let (target, protected) = (Target::at(&tree).unwrap(), nothing_protected());
    let mut walk = Walk { target: &target, protected: &protected, levels: Vec::new() };
    let top = walk.enter(&target.folder, target.name.clone()).unwrap().unwrap();
    std::fs::remove_dir(tree.join("gone")).unwrap();
    assert!(walk.enter(&top, "gone".into()).unwrap().is_none());
    std::fs::create_dir_all(tree.join("came/deeper")).unwrap();
    std::fs::write(tree.join("file"), b"").unwrap();
    assert!(walk.leave(&top).unwrap().is_none(), "it stays, to remove what came");
    let left = walk.levels.last_mut().unwrap();
    assert_eq!(left.folders, ["came"]);
    assert_eq!(leftovers(&tree), ["came"], "the file that came is removed");
    removed(&tree, &protected).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_tree_others_add_to_and_remove_from_meanwhile_is_removed() {
    let dir = scratch();
    let tree = dir.join("tree");
    for n in 0..200 {
        std::fs::create_dir_all(tree.join(format!("{n}/inside"))).unwrap();
    }
    let done = AtomicBool::new(false);
    std::thread::scope(|others| {
        others.spawn(|| {
            for n in (0..200).cycle().take_while(|_| !done.load(Ordering::Relaxed)) {
                let _ = std::fs::remove_dir(tree.join(format!("{n}/inside")));
                std::thread::yield_now();
            }
        });
        others.spawn(|| {
            for n in 0..500 {
                let _ = std::fs::write(tree.join(format!("{}/added-{n}", n % 200)), b"");
            }
        });
        let ended = removed(&tree, &nothing_protected());
        done.store(true, Ordering::Relaxed);
        ended.unwrap();
    });
    assert!(!tree.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
