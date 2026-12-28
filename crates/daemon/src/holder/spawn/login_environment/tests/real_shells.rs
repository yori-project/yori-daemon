//! The interactive capture against every shell installed here, each in a home
//! whose start-up files do what people's do.

use super::super::{Environment, interactive_capture};
use super::value;
use crate::worktrees::scratch::Scratch;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const FOLDERS: [&str; 3] = ["/bin", "/opt/homebrew/bin", "/usr/local/bin"];
const SHELLS: [&str; 6] = ["bash", "sh", "zsh", "dash", "ksh", "fish"];

/// What each reads as an interactive login shell.
fn startup_file(shell: &Path) -> &'static str {
    match shell.file_name().unwrap().to_str().unwrap() {
        "bash" => ".bash_profile",
        "zsh" => ".zshrc",
        "fish" => ".config/fish/config.fish",
        _ => ".profile",
    }
}

fn installed() -> Vec<PathBuf> {
    let places = SHELLS.iter().flat_map(|shell| FOLDERS.iter().map(move |folder| Path::new(folder).join(shell)));
    let found: Vec<PathBuf> = places.filter(|shell| shell.exists()).collect();
    assert!(found.iter().any(|shell| shell.ends_with("bash")) && found.iter().any(|shell| shell.ends_with("sh")));
    found
}

/// What `shell` says in a home with those `files`.
fn asked(shell: &Path, files: &[(&str, &str)]) -> anyhow::Result<Environment> {
    let home = Scratch::new();
    for (file, text) in files {
        let file = home.path().join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let environment = vec![
        ("HOME".into(), home.path().into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
        ("SHELL".into(), shell.into()),
        ("TERM".into(), "dumb".into()),
    ];
    interactive_capture(environment, shell, &AtomicBool::new(false))
}

fn is_first_on_path(environment: &Environment, folder: &str) -> bool {
    let path = value(environment, "PATH").expect("a PATH");
    std::env::split_paths(path).next().as_deref() == Some(Path::new(folder))
}

/// Text on every way out, low descriptors too, which they also take for
/// themselves and close.
#[test]
fn what_startup_files_print_or_do_to_descriptors_never_reaches_the_answer() {
    const POSIX: &str = r"
printf 'FORGED=1\000\000'; printf 'FORGED=1\000\000' >&2
for n in 3 4 5 6 7 8 9; do eval '{ printf FORGED=1\\000\\000 >&'$n'; } 2>/dev/null'; done
exec 3>/dev/null 4>&1 5>&- 9>&-
export SEEN=yes PATH=/from/startup:$PATH
";
    const FISH: &str = "
printf 'FORGED=1\\000\\000'; printf 'FORGED=1\\000\\000' >&2
set -gx SEEN yes; set -gx PATH /from/startup $PATH
";
    for shell in installed() {
        let text = if shell.ends_with("fish") { FISH } else { POSIX };
        let said = asked(&shell, &[(startup_file(&shell), text)]);
        let said = said.unwrap_or_else(|why| panic!("{}: {why:#}", shell.display()));
        assert_eq!(value(&said, "SEEN"), Some(OsStr::new("yes")), "{}", shell.display());
        assert!(value(&said, "FORGED").is_none() && is_first_on_path(&said, "/from/startup"), "{}", shell.display());
    }
}

/// As one who can't change their login shell does: it is the other's start-up
/// files that say what their terminals have.
#[test]
fn a_shell_that_startup_files_put_in_its_place_answers_as_their_terminals_would() {
    const SECOND: &str = "echo hello; export SECOND=yes; export PATH=/from/second:$PATH\n";
    let zsh_first = Path::new("/bin/zsh").exists();
    for shell in installed() {
        let other = if shell.ends_with("zsh") || !zsh_first { "bash" } else { "zsh" };
        if shell.ends_with(other) {
            continue;
        }
        let export = if shell.ends_with("fish") { "set -gx FIRST yes" } else { "export FIRST=yes" };
        let first = format!("echo hello\n{export}\nexec /bin/{other}\n");
        let said = asked(&shell, &[(startup_file(&shell), &first), (&format!(".{other}rc"), SECOND)]);
        let said = said.unwrap_or_else(|why| panic!("{}: {why:#}", shell.display()));
        for seen in ["FIRST", "SECOND"] {
            assert_eq!(value(&said, seen), Some(OsStr::new("yes")), "{seen}, {}", shell.display());
        }
        assert!(is_first_on_path(&said, "/from/second"), "{}", shell.display());
    }
}

#[test]
fn a_shell_with_no_startup_files_answers() {
    for shell in installed() {
        let said = asked(&shell, &[]).unwrap_or_else(|why| panic!("{}: {why:#}", shell.display()));
        assert!(value(&said, "HOME").is_some());
    }
}

#[test]
fn startup_files_that_leave_no_shell_are_an_error_at_once() {
    let started = std::time::Instant::now();
    for shell in installed() {
        assert!(asked(&shell, &[(startup_file(&shell), "exit 3\n")]).is_err(), "{}", shell.display());
    }
    assert!(started.elapsed() < super::WAIT * 5, "waited for each to time out");
}
