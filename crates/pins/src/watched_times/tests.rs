use super::*;
use crate::scratch::Scratch;
use std::time::Duration;

#[test]
fn identical_checkout_restores_files_and_directories_but_changed_inputs_stay_fresh() {
    let scratch = Scratch::new("watched-times");
    let file = scratch.write("refs/heads/main", b"first");
    let root = scratch.path.join("refs");
    let heads = root.join("heads");
    let stamp = scratch.path.join("saved.json");
    let early = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    let later = early + Duration::from_secs(1000);
    let change = |path: &Path, time| File::open(path).unwrap().set_modified(time).unwrap();
    for path in [&root, &heads, &file] {
        change(path, early);
    }
    let inputs = || snapshot(std::slice::from_ref(&root)).unwrap();
    restore(&stamp, inputs()).unwrap();
    record(&stamp, inputs()).unwrap();
    for path in [&root, &heads, &file] {
        change(path, later);
    }
    restore(&stamp, inputs()).unwrap();
    for path in [&root, &heads, &file] {
        assert_eq!(path.metadata().unwrap().modified().unwrap(), early);
    }
    fs::write(&file, b"other").unwrap();
    change(&file, later);
    restore(&stamp, inputs()).unwrap();
    assert_eq!(file.metadata().unwrap().modified().unwrap(), later);
    fs::remove_file(&file).unwrap();
    change(&heads, later);
    restore(&stamp, inputs()).unwrap();
    assert_eq!(heads.metadata().unwrap().modified().unwrap(), later);
    scratch.write("refs/heads/new", b"first");
    change(&heads, later);
    restore(&stamp, inputs()).unwrap();
    assert_eq!(heads.metadata().unwrap().modified().unwrap(), later);
}

#[cfg(unix)]
#[test]
fn a_link_never_restores_the_time_of_its_target() {
    let scratch = Scratch::new("watched-link");
    let outside = scratch.write("outside", b"contents");
    let root = scratch.path.join("build");
    fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
    let stamp = scratch.path.join("saved.json");
    let inputs = || snapshot(std::slice::from_ref(&root)).unwrap();
    record(&stamp, inputs()).unwrap();
    let later = SystemTime::UNIX_EPOCH + Duration::from_secs(4000);
    File::open(&outside).unwrap().set_modified(later).unwrap();
    restore(&stamp, inputs()).unwrap();
    assert_eq!(outside.metadata().unwrap().modified().unwrap(), later);
}
