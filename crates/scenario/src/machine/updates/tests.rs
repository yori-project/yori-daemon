use super::{reads_as_a_release_version, stand_in_files};
use std::path::PathBuf;
use std::process::Command;

#[test]
fn a_stand_in_releases_app_unpacks_to_what_yori_update_runs_and_installs_as_the_real_one_does() {
    let root = tempdir();
    let (at, build) = (root.join("release"), root.join("build"));
    std::fs::create_dir_all(&at).unwrap();
    std::fs::write(&build, b"#!/bin/sh\necho 'yori 9.9.9 (a1b2c3d)'\n").unwrap();
    let sums = stand_in_files(&at, &build, "9.9.9").unwrap();
    let zip = at.join(yori_release::APP_MACOS);
    assert!(sums.lines().any(|line| line.ends_with(&format!("  {}", yori_release::APP_MACOS))), "{sums}");

    // As `yori update` unpacks it (`ditto -x -k`, which a Linux machine
    // lacks): every file at the top, executable, its CRC checked.
    let out = root.join("app");
    let unzipped = Command::new("unzip").arg("-q").arg(&zip).arg("-d").arg(&out).status();
    let unzipped = unzipped
        .unwrap_or_else(|e| panic!("this test unpacks the zip with unzip, which couldn't run ({e}): install unzip"));
    assert!(unzipped.success(), "unzip refused {}", zip.display());
    let (app, installer) = (out.join("yori-app"), out.join("yori-app-install"));
    assert_eq!(said(&mut Command::new(&app)), "yori-app 9.9.9 (stand-in)\n");

    // As `yori update` runs it: `app <yori-app> <install folder>`, into
    // `$YORI_APPS_DIR`.
    let apps = root.join("Applications");
    let installed =
        said(Command::new(&installer).arg("app").arg(&app).arg(root.join("bin")).env("YORI_APPS_DIR", &apps));
    assert_eq!(installed, format!("installed Yori 9.9.9 to {}/Yori.app (stand-in)\n", apps.display()));
    let bundled = apps.join("Yori.app/Contents/MacOS/yori-app");
    assert_eq!(std::fs::read(&bundled).unwrap(), std::fs::read(&app).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

/// What `command` printed, once it succeeded.
fn said(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{command:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn tempdir() -> PathBuf {
    let mut bytes = b"/tmp/yori-stand-in-XXXXXX\0".to_vec();
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(bytes.as_mut_ptr().cast()) };
    assert!(!made.is_null());
    bytes.pop();
    PathBuf::from(String::from_utf8(bytes).unwrap())
}

#[test]
fn a_version_line_reads_as_a_release_only_in_the_form_every_release_reads() {
    for line in ["yori 0.1.2 (a1b2c3d)", "yori 0.1.1 (92b9bb5, local build)", "yori 10.20.30 (0123456789abcdef)"] {
        assert!(reads_as_a_release_version(line), "{line}");
    }
    for line in [
        "yori 0.1.2",
        "yori 0.1.2 (a1b2c3d",
        "yori 0.1 (a1b2c3d)",
        "yori 0.1.2-rc1 (a1b2c3d)",
        "yori 0.1.2 (not-hex)",
        "yori 0.1.2 ()",
        "yori-relay 0.1.2 (a1b2c3d)",
        "0.1.2 (a1b2c3d)",
    ] {
        assert!(!reads_as_a_release_version(line), "{line}");
    }
}
