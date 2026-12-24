use super::*;
use crate::worktrees::scratch::Scratch;
use std::os::unix::fs::PermissionsExt as _;

fn command(folder: &CheckedFolder, path: &Path) -> std::process::Command {
    let mut command = crate::platform::command::new("/bin/pwd");
    command.current_dir(path);
    folder.configure(&mut command, path).unwrap();
    command
}

#[test]
fn a_checked_folder_is_the_actual_child_directory() {
    let scratch = Scratch::new();
    let path = scratch.path().join("work");
    std::fs::create_dir(&path).unwrap();
    let folder = CheckedFolder::capture(&path).unwrap();
    let output = command(&folder, &path).output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), path.to_str().unwrap());
}

#[test]
fn a_replacement_is_refused_before_holder_open_and_after_descriptor_capture() {
    let scratch = Scratch::new();
    let path = scratch.path().join("work");
    std::fs::create_dir(&path).unwrap();
    let folder = CheckedFolder::capture(&path).unwrap();
    let mut prepared = command(&folder, &path);
    std::fs::rename(&path, scratch.path().join("moved")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(CheckedFolder::open(&path, folder.identity()).is_err());
    assert!(prepared.spawn().is_err());
}

#[test]
fn an_unlinked_open_folder_is_refused_without_a_fallback() {
    let scratch = Scratch::new();
    let path = scratch.path().join("work");
    std::fs::create_dir(&path).unwrap();
    let folder = CheckedFolder::capture(&path).unwrap();
    let mut prepared = command(&folder, &path);
    std::fs::remove_dir(&path).unwrap();
    assert!(prepared.spawn().is_err());
    assert!(CheckedFolder::open(&path, folder.identity()).is_err());
}

#[test]
fn a_searchable_folder_does_not_require_directory_listing_permission() {
    let scratch = Scratch::new();
    let path = scratch.path().join("work");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o100)).unwrap();
    let captured = CheckedFolder::capture(&path);
    let result = captured.as_ref().map(|folder| command(folder, &path).output());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.unwrap().unwrap().status.success());
}
