//! Interpreters and their scripts: which interpreter an executable is
//! (macOS's framework Python too), and the script it runs, found from its
//! arguments without ever taking an option's value or code for one.

use super::{INTERPRETERS, MOST_LOOKED_AT, file_name};

/// An interpreter on [`INTERPRETERS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpreter {
    Node,
    Python,
    Bun,
    Deno,
    Ruby,
}

/// Which interpreter the executable `name` is, if any: one on the list,
/// or one of them with a version after it (`python3.12`).
pub(super) fn interpreter(name: &[u8]) -> Option<Interpreter> {
    let kinds = [Interpreter::Node, Interpreter::Python, Interpreter::Bun, Interpreter::Deno, Interpreter::Ruby];
    INTERPRETERS.iter().zip(kinds).find_map(|(listed, kind)| {
        let rest = name.strip_prefix(listed.as_bytes())?;
        rest.iter().all(|b| b.is_ascii_digit() || *b == b'.').then_some(kind)
    })
}

/// macOS's framework Python runs as `…/Python.app/Contents/MacOS/Python`
/// (whatever `python3` started it): Python too. The path is matched
/// without regard to case, as macOS's file systems usually are.
pub(super) fn framework_python(exe: &[u8]) -> Option<Interpreter> {
    let tail = b"python.app/contents/macos/python";
    let at = exe.len().checked_sub(tail.len())?;
    exe[at..].eq_ignore_ascii_case(tail).then_some(Interpreter::Python)
}

/// The name macOS's framework Python is listed by: it runs itself again
/// as `…/Python.app/Contents/MacOS/Python`, losing the name it was run
/// by, so `python` and the version in its path (`python3.14`, from
/// `…/Versions/3.14/Resources/Python.app/…`), else `python3`. `None` for
/// any other executable.
pub(super) fn framework_name(exe: &[u8]) -> Option<Vec<u8>> {
    framework_python(exe)?;
    let tail = b"/resources/python.app/contents/macos/python";
    let rest =
        exe.len().checked_sub(tail.len()).and_then(|at| exe[at..].eq_ignore_ascii_case(tail).then(|| &exe[..at]));
    let version = rest.and_then(|rest| {
        let version = file_name(rest);
        let versions = file_name(rest.get(..rest.len().checked_sub(version.len() + 1)?)?);
        let digits = !version.is_empty() && version.iter().all(|b| b.is_ascii_digit() || *b == b'.');
        (digits && versions.eq_ignore_ascii_case(b"versions")).then_some(version)
    });
    Some([b"python", version.unwrap_or(b"3")].concat())
}

impl Interpreter {
    /// Short options after which there is no script: code given on the
    /// command line, or a module by name, joined to it or not.
    fn no_script_short(self) -> &'static [u8] {
        match self {
            Interpreter::Node | Interpreter::Bun => b"ep",
            Interpreter::Python => b"cm",
            Interpreter::Ruby => b"e",
            Interpreter::Deno => b"",
        }
    }

    /// Long options after which there is no script (`--eval`, `--eval=…`).
    fn no_script_long(self) -> &'static [&'static [u8]] {
        match self {
            Interpreter::Node | Interpreter::Bun => &[b"--eval", b"--print"],
            Interpreter::Python | Interpreter::Ruby | Interpreter::Deno => &[],
        }
    }

    /// Short options known to take no value, accepted in checked mode.
    fn flags_short(self) -> &'static [u8] {
        match self {
            Interpreter::Python => b"u",
            Interpreter::Node | Interpreter::Bun | Interpreter::Deno | Interpreter::Ruby => b"",
        }
    }

    /// Short options whose value is the rest of the argument, else the next.
    fn value_short(self) -> &'static [u8] {
        match self {
            Interpreter::Node => b"rC",
            Interpreter::Python => b"WX",
            Interpreter::Ruby => b"IrCE",
            Interpreter::Bun => b"r",
            // Deno's `-r` is `--reload`, which takes none.
            Interpreter::Deno => b"c",
        }
    }

    /// Long options known to take no value: the scan carries on after them.
    /// After any other long option without `=` (one whose value may be the
    /// next argument) there is no script: no list of options with values
    /// is ever complete, so the scan fails safe.
    fn flags_long(self) -> &'static [&'static [u8]] {
        match self {
            Interpreter::Node => &[
                b"--no-warnings",
                b"--no-deprecation",
                b"--trace-warnings",
                b"--trace-uncaught",
                b"--inspect",
                b"--inspect-brk",
                b"--watch",
                b"--enable-source-maps",
                b"--experimental-strip-types",
                b"--experimental-vm-modules",
                b"--expose-gc",
                b"--preserve-symlinks",
                b"--use-strict",
            ],
            Interpreter::Bun => &[
                b"--hot",
                b"--watch",
                b"--smol",
                b"--bun",
                b"--no-install",
                b"--silent",
                b"--inspect",
                b"--inspect-brk",
            ],
            Interpreter::Deno => &[
                b"--allow-all",
                b"--allow-read",
                b"--allow-write",
                b"--allow-net",
                b"--allow-env",
                b"--allow-run",
                b"--allow-sys",
                b"--allow-ffi",
                b"--no-check",
                b"--check",
                b"--reload",
                b"--watch",
                b"--quiet",
                b"--unstable",
                b"--no-prompt",
                b"--no-config",
                b"--no-lock",
                b"--no-remote",
                b"--no-npm",
                b"--cached-only",
                b"--inspect",
                b"--inspect-brk",
            ],
            Interpreter::Ruby => &[b"--disable-gems", b"--jit", b"--yjit", b"--verbose"],
            Interpreter::Python => &[],
        }
    }

    /// Long options whose value is the next argument, unless given with `=`.
    fn value_long(self) -> &'static [&'static [u8]] {
        match self {
            Interpreter::Node => &[
                b"--require",
                b"--import",
                b"--loader",
                b"--experimental-loader",
                b"--env-file",
                b"--conditions",
                b"--input-type",
                b"--title",
                b"--watch-path",
            ],
            Interpreter::Bun => &[b"--preload", b"--config", b"--env-file", b"--cwd"],
            Interpreter::Deno => &[b"--config", b"--import-map", b"--cert"],
            Interpreter::Python | Interpreter::Ruby => &[],
        }
    }

    /// A subcommand before the script (`bun run x.ts`, `deno run x.ts`).
    fn runs_with(self, word: &[u8]) -> bool {
        matches!(self, Interpreter::Bun | Interpreter::Deno) && word == b"run"
    }
}

/// What an option argument says about the script after it.
enum Said {
    /// Code or a module follows, or is in it: there is no script.
    NoScript,
    /// The next argument is its value.
    TakesNext,
    /// Nothing: carry on.
    Nothing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Display,
    Checked,
}

/// What option argument `arg` (starting with `-`, not `-` or `--`) of
/// `interpreter` says. Short options may be clustered (`-Bc`, `-ne`) and
/// take their value joined (`-cCODE`, `-Ilib`); long ones may take theirs
/// after `=`.
fn option(interpreter: Interpreter, arg: &[u8], purpose: Purpose) -> Said {
    if arg.starts_with(b"--") {
        return long_option(interpreter, arg);
    }
    let letters = &arg[1..];
    for (at, letter) in letters.iter().enumerate() {
        if interpreter.no_script_short().contains(letter) {
            return Said::NoScript;
        }
        if interpreter.value_short().contains(letter) {
            // The rest of the argument is its value, if there is a rest.
            return if at + 1 < letters.len() { Said::Nothing } else { Said::TakesNext };
        }
        if purpose == Purpose::Checked && !interpreter.flags_short().contains(letter) {
            return Said::NoScript;
        }
    }
    Said::Nothing
}

fn long_option(interpreter: Interpreter, arg: &[u8]) -> Said {
    let (name, joined) = match arg.iter().position(|&b| b == b'=') {
        Some(at) => (&arg[..at], true),
        None => (arg, false),
    };
    if interpreter.no_script_long().contains(&name) {
        return Said::NoScript;
    }
    if joined || interpreter.flags_long().contains(&name) {
        return Said::Nothing;
    }
    if interpreter.value_long().contains(&name) {
        return Said::TakesNext;
    }
    // Unknown: its value may be the next argument, which is then never
    // taken for the script.
    Said::NoScript
}

/// The script `interpreter` runs, from its arguments `args` (`argv[0]`
/// first): the first that isn't an option or an option's value, if
/// `is_file` says it is one. `None` for code on the command line (`-c`,
/// `-e`, joined or clustered too), a module (`-m`), standard input, or
/// anything else.
pub(super) fn script(interpreter: Interpreter, args: &[Vec<u8>], is_file: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
    parse_script(interpreter, args, is_file, Purpose::Display)
}

pub(super) fn checked_script(interpreter: Interpreter, args: &[Vec<u8>]) -> Option<Vec<u8>> {
    parse_script(interpreter, args, |_| true, Purpose::Checked)
}

fn parse_script(
    interpreter: Interpreter,
    args: &[Vec<u8>],
    is_file: impl Fn(&[u8]) -> bool,
    purpose: Purpose,
) -> Option<Vec<u8>> {
    let mut rest = args.iter().skip(1).take(MOST_LOOKED_AT);
    let mut first = true;
    while let Some(arg) = rest.next() {
        let arg = arg.as_slice();
        if std::mem::take(&mut first) && interpreter.runs_with(arg) {
            continue;
        }
        let candidate = match arg {
            b"--" => rest.next()?.as_slice(),
            b"-" => return None,
            _ if arg.starts_with(b"-") => {
                skip_option_value(option(interpreter, arg, purpose), &mut rest)?;
                continue;
            }
            _ => arg,
        };
        return is_file(candidate).then(|| candidate.to_vec());
    }
    None
}

fn skip_option_value<'a>(said: Said, rest: &mut impl Iterator<Item = &'a Vec<u8>>) -> Option<()> {
    match said {
        Said::NoScript => None,
        Said::TakesNext => rest.next().map(|_| ()),
        Said::Nothing => Some(()),
    }
}
