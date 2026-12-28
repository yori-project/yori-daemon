use std::path::{Path, PathBuf};

/// POSIX shells whose `exec` builtin accepts options (`-a`, `-c`, `-l`) and
/// therefore understands `--` before the command name.
const EXEC_DASH_SHELLS: &[&str] = &["bash", "zsh", "ksh", "ksh93", "mksh", "oksh", "loksh"];

/// POSIX shells whose `exec` builtin takes no options (e.g. `dash`, Debian
/// `/bin/sh`) and treats `--` as the program to execute.
const PLAIN_POSIX_SHELLS: &[&str] = &["sh", "dash", "ash", "yash", "posh"];

/// Yori's programs folder goes back first on `PATH`: the login profile, which
/// has run by then, may have moved it or dropped it.
pub(super) const POSIX_RUN: &str = r#"PATH="${YORI_PROGRAMS:+$YORI_PROGRAMS:}$PATH" exec "$@""#;
pub(super) const POSIX_EXEC_DASH_RUN: &str = r#"PATH="${YORI_PROGRAMS:+$YORI_PROGRAMS:}$PATH" exec -- "$@""#;
pub(super) const FISH_RUN: &str = "set -q YORI_PROGRAMS; and set -gx PATH $YORI_PROGRAMS $PATH; exec -- $argv";

/// How an exec runs `argv` through the login shell `shell`, so the user's
/// login profile sets its `PATH`: the program and its arguments.
/// - A POSIX shell (`sh`, `bash`, `zsh`, …): `$SHELL -l -c '… exec "$@"' <name> argv…`
///   (with `exec --` on shells whose `exec` parses flags).
/// - fish: `fish -l -c '… exec -- $argv' -- argv…` (it has no `"$@"`; its
///   `$argv` is a list, each element one argument).
/// - Any other (nushell, csh, tcsh, …: none takes `"$@"`):
///   `/bin/sh -l -c '… exec "$@"' sh argv…`, so the command still runs,
///   with the system's login profile rather than that shell's.
pub fn login_command(shell: &Path, argv: &[String]) -> (PathBuf, Vec<String>) {
    let name = shell.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // A login shell's name may start with `-`.
    let kind = name.trim_start_matches('-');
    let mut args: Vec<String> = ["-l", "-c"].iter().map(|s| s.to_string()).collect();
    let program = if kind == "fish" {
        args.extend([FISH_RUN.to_string(), "--".to_string()]);
        shell.to_path_buf()
    } else if EXEC_DASH_SHELLS.contains(&kind) {
        args.extend([POSIX_EXEC_DASH_RUN.to_string(), kind.to_string()]);
        shell.to_path_buf()
    } else if PLAIN_POSIX_SHELLS.contains(&kind) {
        args.extend([POSIX_RUN.to_string(), kind.to_string()]);
        shell.to_path_buf()
    } else {
        args.extend([POSIX_RUN.to_string(), "sh".to_string()]);
        PathBuf::from("/bin/sh")
    };
    args.extend(argv.iter().cloned());
    (program, args)
}
