//! `yori relay` is a message now: the relay is its own program,
//! `yori-relay`, whose tests are the relay's. Whatever it is given, it says
//! where the relay went and exits 1, running nothing and making no home.

use std::process::{Command, Stdio};

/// What `yori relay` says, the one line on stderr, whatever its arguments.
const MOVED: &str = "yori: the relay is its own program now, yori-relay, released at \
                     https://github.com/yori-project/yori-relay/releases: run yori-relay with the same arguments, \
                     and it uses this relay's key (so its pin) where yori relay kept it\n";

#[test]
fn yori_relay_says_where_the_relay_went_whatever_it_is_given() {
    let folder = std::env::temp_dir().join(format!("yori-relay-cli-{}", std::process::id()));
    let (home, yori_home) = (folder.join("home"), folder.join("yori-home"));
    std::fs::create_dir_all(&home).unwrap();
    let given: [&[&str]; 9] = [
        &[],
        &["--pin"],
        &["--listen", "127.0.0.1:0"],
        &["--help"],
        &["-h"],
        &["--version"],
        &["help"],
        &["--place-grace", "59"],
        &["no such thing", "--nor-this"],
    ];
    for arguments in given {
        let output = Command::new(env!("CARGO_BIN_EXE_yori"))
            .arg("relay")
            .args(arguments)
            .env("HOME", &home)
            .env("YORI_HOME", &yori_home)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{arguments:?}: {said}");
        assert_eq!(said, MOVED, "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}: {}", String::from_utf8_lossy(&output.stdout));
    }
    assert!(!yori_home.exists(), "a home was made");
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0, "something was made in HOME");
    std::fs::remove_dir_all(&folder).unwrap();
}
