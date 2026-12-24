use super::*;
use crate::worktrees::scratch::Scratch;

#[test]
fn detects_replaced_changed_and_nonexecutable_commands() {
    let scratch = Scratch::new();
    let executable = scratch.program("agent", "exit 0\n");
    let command = Command::new(executable.to_str().unwrap().into(), vec!["literal;argument".into()]).unwrap();
    let installed = InstalledCommand::capture(command.clone()).unwrap();
    installed.recheck().unwrap();
    assert_eq!(installed.command().argv()[1], "literal;argument");
    std::fs::write(&executable, "#!/bin/sh\nexit 1\nchanged\n").unwrap();
    assert!(installed.recheck().is_err());
    std::fs::remove_file(&executable).unwrap();
    scratch.program("agent", "exit 0\n");
    assert!(installed.recheck().is_err());
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(executable, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(InstalledCommand::capture(command).is_err());
}

#[test]
fn directory_cannot_be_selected_as_executable() {
    let scratch = Scratch::new();
    let command = Command::new(scratch.path().to_str().unwrap().into(), vec![]).unwrap();
    assert!(InstalledCommand::capture(command).is_err());
}
