//! The build copies' tests: a copy is made once, private and checked, a
//! binary changed while it is copied is never put in place, and copies
//! nobody runs are pruned.

use super::*;

fn scratch() -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("yori-builds-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_binary_changed_while_it_is_copied_is_never_put_in_place() {
    let home = scratch();
    let exe = home.join("exe");
    std::fs::write(&exe, b"pretend this is a yori binary, more than eight bytes").unwrap();
    let built = version::build_of(&exe).unwrap().build;
    for change in [&b"another binary written in place, also long enough"[..], b"cut"] {
        // Written in place (the same file, so the open one changes too).
        let changing = || std::fs::OpenOptions::new().write(true).truncate(true).open(&exe).unwrap();
        let why = format!(
            "{:#}",
            prepare_with(&home, &exe, || std::io::Write::write_all(&mut changing(), change).unwrap()).unwrap_err()
        );
        assert!(why.contains("changed while it was copied") && why.contains(&built), "{why}");
        let left: Vec<_> = std::fs::read_dir(dir(&home)).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(left.is_empty(), "{left:?}");
        std::fs::write(&exe, b"pretend this is a yori binary, more than eight bytes").unwrap();
    }
    // Unchanged, it is put in place.
    assert_eq!(prepare(&home, &exe).unwrap().build, built);
    assert!(checks_out(&home, &built));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_shared_copy_is_made_once_and_linked_into_each_home() {
    use std::os::unix::fs::MetadataExt as _;
    let root = scratch();
    let exe = root.join("exe");
    std::fs::write(&exe, b"pretend this is a yori binary, more than eight bytes").unwrap();
    let parent = root.join("shared");
    let shared = Shared::for_this_process(&parent, &exe).unwrap();
    assert!(Arc::ptr_eq(&shared, &Shared::for_this_process(&parent, &exe).unwrap()), "made twice");
    let built = version::build_of(&exe).unwrap();
    assert_eq!(shared.build(), &built);
    let (a, b) = (root.join("a"), root.join("b"));
    for home in [&a, &b] {
        shared.place(home).unwrap();
        shared.place(home).unwrap();
        // A daemon starting there finds it checks out, and writes nothing.
        assert_eq!(prepare(home, &exe).unwrap(), built);
    }
    let (ca, cb) = (binary(&a, &built.build), binary(&b, &built.build));
    assert_eq!(std::fs::metadata(&ca).unwrap().ino(), std::fs::metadata(&cb).unwrap().ino());
    assert_eq!(std::fs::read(&ca).unwrap(), std::fs::read(&exe).unwrap());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_copy_is_private_checked_made_again_and_pruned() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = scratch();
    let log = Log::default();
    let exe = home.join("exe");
    std::fs::write(&exe, b"pretend this is a yori binary, more than eight bytes").unwrap();
    let info = prepare(&home, &exe).unwrap();
    let copy = binary(&home, &info.build);
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&exe).unwrap());
    for d in [dir(&home), copy.parent().unwrap().to_path_buf()] {
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700, "{}", d.display());
    }
    assert_eq!(ensure(&home, &exe, &info.build, &log).unwrap(), copy);

    // Starting again on the same build keeps the copy as it is (the
    // same file, not written again); a damaged one is made again.
    use std::os::unix::fs::MetadataExt as _;
    let inode = std::fs::metadata(&copy).unwrap().ino();
    assert_eq!(prepare(&home, &exe).unwrap(), info);
    assert_eq!(std::fs::metadata(&copy).unwrap().ino(), inode, "the copy was written again");
    std::fs::write(&copy, b"damaged").unwrap();
    assert_eq!(prepare(&home, &exe).unwrap(), info);
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&exe).unwrap());

    // Missing or damaged: made again from the binary, which is still the build.
    std::fs::remove_file(&copy).unwrap();
    assert_eq!(ensure(&home, &exe, &info.build, &log).unwrap(), copy);
    std::fs::write(&copy, b"damaged").unwrap();
    ensure(&home, &exe, &info.build, &log).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&exe).unwrap());

    // The binary is another build now: reported, not made from it.
    std::fs::write(&exe, b"a newer binary, also more than eight bytes").unwrap();
    std::fs::remove_file(&copy).unwrap();
    let why = format!("{:#}", ensure(&home, &exe, &info.build, &log).unwrap_err());
    assert!(why.contains("is missing") && why.contains("yori restart"), "{why}");
    assert!(!copy.exists());

    // Pruning keeps only what it's told to, and the temp files of
    // processes still running (the next daemon copying its binary
    // during a handover), never those of processes gone.
    let other = prepare(&home, &exe).unwrap();
    let mut gone = std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
    gone.wait().unwrap();
    std::fs::write(dir(&home).join(format!(".yori.{}.tmp", gone.id())), b"left by a crash").unwrap();
    let copying = format!(".yori.{}.tmp", std::os::unix::process::parent_id());
    std::fs::write(dir(&home).join(&copying), b"being copied").unwrap();
    prune(&home, &BTreeSet::from([other.build.clone()]), &log);
    let mut left: Vec<_> = std::fs::read_dir(dir(&home)).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, [std::ffi::OsString::from(&copying), std::ffi::OsString::from(&other.build)]);
    std::fs::remove_dir_all(&home).unwrap();
}
