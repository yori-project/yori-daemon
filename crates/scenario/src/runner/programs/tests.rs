use super::*;
use std::os::unix::fs::PermissionsExt as _;

/// A folder of this test's own, gone when dropped.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn folder(name: &str) -> Folder {
    let path = std::env::temp_dir().join(format!("yori-programs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    Folder(path)
}

/// A program at `path` that says `version` to `--version`.
fn saying(path: &Path, version: &str) {
    std::fs::write(path, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn never_built() -> Result<PathBuf> {
    panic!("a program the run doesn't need, or one a variable names, was built")
}

#[test]
fn a_named_build_is_used_and_said_by_its_version_and_a_program_not_needed_is_not_had() {
    let dir = folder("named");
    let named = dir.0.join("yori");
    saying(&named, "yori 9.9.9 (stand-in)");
    // SAFETY: this test's own variables, which nothing else reads.
    unsafe { std::env::set_var("YORI_TEST_PROGRAMS_NAMED", &named) };
    let programs = [
        Program {
            name: "yori",
            named_by: "YORI_TEST_PROGRAMS_NAMED",
            needed: |_| true,
            origin: Origin::Built(never_built),
            used: drop,
        },
        Program {
            name: "other",
            named_by: "YORI_TEST_PROGRAMS_UNSET",
            needed: |_| false,
            origin: Origin::Built(never_built),
            used: drop,
        },
    ];
    let ready = prepare(&programs, &[]).unwrap();
    assert_eq!(ready, [("yori", named.clone())]);
    let said = ProgramRecord {
        name: "yori".into(),
        version: "yori 9.9.9 (stand-in)".into(),
        from: "YORI_TEST_PROGRAMS_NAMED".into(),
    };
    assert_eq!(prepared(), [said]);
}

#[test]
fn a_named_file_that_isnt_executable_is_refused_naming_the_variable() {
    let dir = folder("refused");
    let named = dir.0.join("yori");
    std::fs::write(&named, "not a program").unwrap();
    // SAFETY: this test's own variable, which nothing else reads.
    unsafe { std::env::set_var("YORI_TEST_PROGRAMS_REFUSED", &named) };
    let programs = [Program {
        name: "yori",
        named_by: "YORI_TEST_PROGRAMS_REFUSED",
        needed: |_| true,
        origin: Origin::Built(never_built),
        used: drop,
    }];
    let why = prepare(&programs, &[]).unwrap_err().to_string();
    assert!(why.starts_with("YORI_TEST_PROGRAMS_REFUSED is "), "{why}");
    assert!(why.contains("isn't an executable file"), "{why}");
}

#[test]
fn a_program_with_no_variable_set_is_built_by_its_end() {
    fn built() -> Result<PathBuf> {
        Ok(PathBuf::from("/bin/echo"))
    }
    let programs = [Program {
        name: "echo",
        named_by: "YORI_TEST_PROGRAMS_NEVER_SET",
        needed: |_| true,
        origin: Origin::Built(built),
        used: drop,
    }];
    assert_eq!(prepare(&programs, &[]).unwrap(), [("echo", PathBuf::from("/bin/echo"))]);
}
