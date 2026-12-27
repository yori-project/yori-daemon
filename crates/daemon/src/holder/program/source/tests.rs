use super::{
    ExpectedLaunch,
    image::{FileIdentity, MAX_CHECKED_ARGUMENTS, NativeImage, complete_arguments},
};
use crate::{holder::checked_command, worktrees::scratch::Scratch};
use std::{
    io::{Read as _, Write as _},
    os::unix::fs::PermissionsExt as _,
    path::Path,
    process::{Child, Command, Stdio},
};

#[test]
fn complete_arguments_reject_missing_terminators_and_oversize_without_prefix_hashing() {
    assert!(complete_arguments(b"agent\0partial").is_none());
    assert!(complete_arguments(b"").is_none());
    assert!(complete_arguments(b"\0").is_none());
    let mut bytes = vec![b'x'; MAX_CHECKED_ARGUMENTS];
    bytes.push(0);
    assert!(complete_arguments(&bytes).is_none());
    bytes.remove(0);
    assert_eq!(complete_arguments(&bytes).unwrap()[0].len(), MAX_CHECKED_ARGUMENTS - 1);
    assert_eq!(complete_arguments(b"agent\0\0literal\0").unwrap(), [b"agent".to_vec(), vec![], b"literal".to_vec()]);
}

#[test]
fn checked_procargs2_decodes_exact_argc_boundaries_and_rejects_truncation() {
    use super::image::parse_checked_procargs2;
    let mut raw = Vec::new();
    raw.extend_from_slice(&3i32.to_ne_bytes());
    raw.extend_from_slice(b"/usr/local/bin/agent\0\0\0\0");
    raw.extend_from_slice(b"agent\0\0literal\0SECRET=env\0");
    assert_eq!(parse_checked_procargs2(&raw).unwrap(), vec![b"agent".to_vec(), Vec::new(), b"literal".to_vec()]);
    // Truncated before argc-th NUL terminator must fail closed.
    let mut truncated = Vec::new();
    truncated.extend_from_slice(&2i32.to_ne_bytes());
    truncated.extend_from_slice(b"/bin/agent\0\0agent\0partial");
    assert!(parse_checked_procargs2(&truncated).is_none());
    // Zero argc or empty exec path must fail closed.
    let mut zero = Vec::new();
    zero.extend_from_slice(&0i32.to_ne_bytes());
    zero.extend_from_slice(b"/bin/agent\0");
    assert!(parse_checked_procargs2(&zero).is_none());
    let mut empty_exec = Vec::new();
    empty_exec.extend_from_slice(&1i32.to_ne_bytes());
    empty_exec.extend_from_slice(b"\0agent\0");
    assert!(parse_checked_procargs2(&empty_exec).is_none());
}

#[test]
fn literal_argument_boundaries_and_script_identity_change_the_snapshot() {
    let scratch = Scratch::new();
    let path = scratch.path().join("script");
    std::fs::write(&path, "first").unwrap();
    let mut image = NativeImage {
        executable: FileIdentity::capture(Path::new("/bin/cat")).unwrap(),
        arguments: vec![b"agent".to_vec(), b"ab".to_vec(), b"c".to_vec()],
        script: FileIdentity::capture(&path),
    };
    let before = image.fingerprint();
    image.arguments = vec![b"agent".to_vec(), b"a".to_vec(), b"bc".to_vec()];
    assert_ne!(before, image.fingerprint());
    let before = image.fingerprint();
    std::fs::rename(&path, scratch.path().join("old-script")).unwrap();
    std::fs::write(&path, "first").unwrap();
    image.script = FileIdentity::capture(&path);
    assert_ne!(before, image.fingerprint());
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// The native argument snapshot can be unavailable during process startup.
// Wait for the program itself to answer before inspecting it.
fn ready_cat(path: &Path) -> Process {
    let mut child = Process(Command::new(path).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap());
    child.0.stdin.as_mut().unwrap().write_all(b"ready").unwrap();
    let mut ready = [0; 5];
    child.0.stdout.as_mut().unwrap().read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"ready");
    child
}

#[test]
fn expected_launch_matches_the_native_executable_and_every_literal_argument() {
    let path = Path::new("/bin/cat");
    let command = checked_command::capture(path).unwrap();
    let argv = vec!["/bin/cat".into()];
    let expected = ExpectedLaunch::capture(&argv, &command).unwrap();
    let child = ready_cat(path);
    let mut observed = NativeImage::capture(child.0.id()).unwrap();
    assert!(expected.verify(&observed).is_ok());
    observed.arguments.push(b"different".to_vec());
    assert!(expected.verify(&observed).is_err());
}

#[test]
fn native_executable_identity_is_not_the_replacement_at_its_old_path() {
    let scratch = Scratch::new();
    let path = scratch.path().join("cat");
    std::fs::copy("/bin/cat", &path).unwrap();
    let child = ready_cat(&path);
    let original = scratch.path().join("original");
    std::fs::create_dir(&original).unwrap();
    std::fs::rename(&path, original.join("cat")).unwrap();
    std::fs::copy("/bin/cat", &path).unwrap();
    let observed = NativeImage::capture(child.0.id()).unwrap();
    assert!(observed.executable != FileIdentity::capture(&path).unwrap());
    let argv = vec![path.to_str().unwrap().to_owned()];
    let expected = ExpectedLaunch::capture(&argv, &checked_command::capture(&path).unwrap()).unwrap();
    assert!(expected.verify(&observed).is_err());
}

#[test]
fn ambiguous_interpreter_wrappers_do_not_receive_an_origin() {
    let scratch = Scratch::new();
    let path = scratch.path().join("program");
    for header in ["#!/usr/bin/env node\n", "#!/bin/sh\n", "#!relative\n", "#!"] {
        std::fs::write(&path, header).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let argv = vec![path.to_str().unwrap().to_owned()];
        let command = checked_command::capture(&path).unwrap();
        assert!(ExpectedLaunch::capture(&argv, &command).is_err());
    }
}

#[test]
fn env_interpreter_wrapper_resolves_strictly_on_absolute_path_and_matches_live_child() {
    let scratch = Scratch::new();
    let bin = scratch.folder("bin");
    let fake_python = bin.join("python3");
    std::fs::copy("/usr/bin/python3", &fake_python).unwrap();
    let script = scratch.path().join("agent");
    std::fs::write(&script, "#!/usr/bin/env python3\nimport time\ntime.sleep(30)\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let argv = vec![script.to_str().unwrap().to_owned()];
    let command = checked_command::capture(&script).unwrap();

    // Relative PATH entries must never be used to resolve env interpreters.
    assert!(ExpectedLaunch::capture_with_path(&argv, &command, Some(std::ffi::OsStr::new("bin:."))).is_err());
    // Unknown env targets (like sh/bash) still fail closed even with PATH.
    let shell_script = scratch.path().join("shell-agent");
    std::fs::write(&shell_script, "#!/usr/bin/env bash\nsleep 30\n").unwrap();
    std::fs::set_permissions(&shell_script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let shell_argv = vec![shell_script.to_str().unwrap().to_owned()];
    let shell_cmd = checked_command::capture(&shell_script).unwrap();
    assert!(ExpectedLaunch::capture_with_path(&shell_argv, &shell_cmd, Some(bin.as_os_str())).is_err());

    // Absolute PATH resolves pinned interpreter + exec_argv and matches the live process.
    let resolved = ExpectedLaunch::capture_with_path(&argv, &command, Some(bin.as_os_str())).unwrap();
    let exec_argv = resolved.exec_argv.expect("env wrapper should yield direct interpreter exec_argv");
    assert_eq!(exec_argv, vec![fake_python.to_str().unwrap().to_owned(), script.to_str().unwrap().to_owned()]);
    let child = Process(
        Command::new(&exec_argv[0]).args(&exec_argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap(),
    );
    let observed = NativeImage::capture(child.0.id()).unwrap();
    assert!(resolved.expected.verify(&observed).is_ok());
}

#[test]
fn ambiguous_or_unidentified_interpreter_scripts_are_refused_not_omitted() {
    use super::image::script_path;
    for arguments in [
        vec![b"node".to_vec(), b"--unknown-option".to_vec(), b"script.js".to_vec()],
        vec![b"node".to_vec(), b"-z".to_vec(), b"option-value.js".to_vec(), b"script.js".to_vec()],
        vec![b"node".to_vec(), b"-e".to_vec(), b"code".to_vec()],
        vec![b"node".to_vec()],
    ] {
        assert!(script_path(b"/usr/bin/node", &arguments).is_err());
    }
    let mut arguments = vec![b"node".to_vec()];
    arguments.extend(std::iter::repeat_n(b"--no-warnings".to_vec(), 16));
    arguments.push(b"script.js".to_vec());
    assert!(script_path(b"/usr/bin/node", &arguments).is_err());
    assert_eq!(
        script_path(b"/usr/bin/node", &[b"node".to_vec(), b"/work/script.js".to_vec()]).unwrap(),
        Some(b"/work/script.js".to_vec())
    );
    assert!(script_path(b"/bin/cat", &[b"cat".to_vec()]).unwrap().is_none());
}

#[test]
fn checked_interpreter_parsing_keeps_option_values_out_of_script_identity() {
    use super::super::interpreter::{Interpreter, checked_script, script};
    let arguments = ["node", "-r", "preload.js", "script.js"].map(|argument| argument.as_bytes().to_vec());
    assert_eq!(checked_script(Interpreter::Node, &arguments), Some(b"script.js".to_vec()));
    let arguments = ["python3", "-B", "script.py"].map(|argument| argument.as_bytes().to_vec());
    assert_eq!(script(Interpreter::Python, &arguments, |_| true), Some(b"script.py".to_vec()));
    assert!(checked_script(Interpreter::Python, &arguments).is_none());
}

#[test]
fn unsupported_short_options_cannot_bind_an_option_value_as_the_script() {
    use super::image::script_path;
    let scratch = Scratch::new();
    let option_value = scratch.file("option-value", "value");
    let script = scratch.file("main.js", "script");
    for (executable, option) in
        [("/usr/bin/node", "-Z"), ("/usr/bin/node", "-ZZ"), ("/usr/bin/node", "-Zr"), ("/usr/bin/python3", "-B")]
    {
        let arguments = [executable, option, option_value.to_str().unwrap(), script.to_str().unwrap()]
            .map(|argument| argument.as_bytes().to_vec());
        assert!(script_path(executable.as_bytes(), &arguments).is_err(), "accepted unsupported option {option}");
    }
}

#[test]
fn checked_script_preserves_known_option_value_boundaries() {
    use super::image::script_path;
    let scratch = Scratch::new();
    let option_value = scratch.file("option-value", "value");
    let script = scratch.file("main.js", "script");
    let script = script.to_str().unwrap();
    for arguments in [
        vec!["node", "-r", option_value.to_str().unwrap(), script],
        vec!["node", "-rZ", script],
        vec!["node", "--no-warnings", script],
        vec!["python3", "-u", script],
    ] {
        let executable = if arguments[0] == "python3" { b"/usr/bin/python3".as_slice() } else { b"/usr/bin/node" };
        let arguments: Vec<Vec<u8>> = arguments.iter().map(|argument| argument.as_bytes().to_vec()).collect();
        assert_eq!(script_path(executable, &arguments).unwrap(), Some(script.as_bytes().to_vec()));
    }
}

#[test]
fn interpreter_subcommands_and_relative_words_are_not_script_identity() {
    use super::image::script_path;
    for (executable, arguments) in [
        ("/usr/bin/node", vec!["node", "inspect", "/work/script.js"]),
        ("/usr/bin/deno", vec!["deno", "task", "/work/script.ts"]),
        ("/usr/bin/deno", vec!["deno", "--quiet", "run", "/work/script.ts"]),
        ("/usr/bin/python3", vec!["python3", "script.py"]),
        ("/usr/bin/python3", vec!["python3", "./script.py"]),
    ] {
        let arguments: Vec<Vec<u8>> = arguments.iter().map(|argument| argument.as_bytes().to_vec()).collect();
        assert!(script_path(executable.as_bytes(), &arguments).is_err());
    }
    let arguments = ["deno", "run", "/work/script.ts"].map(|argument| argument.as_bytes().to_vec());
    assert_eq!(script_path(b"/usr/bin/deno", &arguments).unwrap(), Some(b"/work/script.ts".to_vec()));
}
