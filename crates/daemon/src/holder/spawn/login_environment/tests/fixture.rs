use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_secs(6);

fn main() -> io::Result<()> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.first().is_some_and(|argument| argument == "-l") {
        return login_shell(&arguments);
    }
    let mode = arguments.first().and_then(|mode| mode.to_str()).ok_or_else(|| io::Error::other("missing mode"))?;
    let folder = Path::new(arguments.get(1).ok_or_else(|| io::Error::other("missing fixture folder"))?);
    if mode == "target" {
        return std::fs::write(folder.join("target-started"), b"started");
    }
    if mode == "sleep" {
        std::fs::write(folder.join("descendant"), std::process::id().to_string())?;
        std::thread::sleep(LIFETIME);
        return Ok(());
    }
    std::fs::write(folder.join("leader"), std::process::id().to_string())?;
    let mut input = [0; 1];
    if io::stdin().read(&mut input)? != 0 {
        return Err(io::Error::other("capture stdin is not null"));
    }
    let channel = std::env::var_os("FIXTURE_CHANNEL").ok_or_else(|| io::Error::other("missing channel"))?;
    let mut pipe = File::options().write(true).open(channel)?;
    io::stdout().write_all(b"FORGED=stdout\0\0")?;
    io::stderr().write_all(b"FORGED=stderr\0\0")?;
    run_mode(mode, folder, &mut pipe)
}

fn run_mode(mode: &str, folder: &Path, pipe: &mut File) -> io::Result<()> {
    match mode {
        "complete" => pipe.write_all(b"CAPTURED=yes\0\0"),
        "partial" => pipe.write_all(b"CAPTURED=yes\0"),
        "malformed" => pipe.write_all(b"not-an-assignment\0\0"),
        "failed" => {
            pipe.write_all(b"CAPTURED=yes\0")?;
            std::process::exit(2);
        }
        "oversized" => pipe.write_all(&vec![b'x'; 1024 * 1024 + 1]),
        "hung" => {
            pipe.write_all(b"CAPTURED=yes\0")?;
            std::thread::sleep(LIFETIME);
            Ok(())
        }
        "tagged" => {
            let tag = std::env::var("FIXTURE_TAG").map_err(io::Error::other)?;
            pipe.write_all(format!("TAG={tag}\0\0").as_bytes())
        }
        "descendant" => descendant(folder, pipe),
        _ => Err(io::Error::other("unknown fixture mode")),
    }
}

fn descendant(folder: &Path, pipe: &mut File) -> io::Result<()> {
    let mut child = command(std::env::current_exe()?)
        .arg("sleep")
        .arg(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while std::fs::read_to_string(folder.join("descendant")).is_err() {
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::other("descendant did not start"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    pipe.write_all(b"CAPTURED=yes\0\0")?;
    child.wait()?;
    Ok(())
}

fn login_shell(arguments: &[OsString]) -> io::Result<()> {
    if arguments.len() < 5
        || arguments[1] != "-c"
        || !arguments[2].to_string_lossy().ends_with("exec -- \"$@\"")
        || arguments[3] != "bash"
    {
        return Err(io::Error::other("unexpected login-shell adapter arguments"));
    }
    if std::env::var_os("FIXTURE_PROFILE").as_deref() != Some(std::ffi::OsStr::new("yes")) {
        return Err(io::Error::other("fixture profile was not selected"));
    }
    io::stdout().write_all(b"FORGED=profile-stdout\0\0")?;
    io::stderr().write_all(b"FORGED=profile-stderr\0\0")?;
    profile_barrier()?;
    let mut command = command(&arguments[4]);
    command
        .args(&arguments[5..])
        .env("PATH", "/fixture/login/bin:/usr/bin:/bin")
        .env("LOGIN_EXPORT", "literal '$()' value")
        .env_remove("REMOVE_BY_PROFILE");
    if let Some(folder) = std::env::var_os("FIXTURE_PROFILE_DIRECTORY") {
        command.current_dir(&folder).env("PWD", &folder);
        command.env("TERM", "profile-term").env("YORI_HOME", "profile-home").env("YORI_TOKEN", "profile-token");
        command.env("YORI_BIN", "forbidden").env("YORI_APP_YORI", "forbidden");
        command.env("YORI_ZSH_DIR", "internal").env("YORI_BASH_RC", "internal");
    }
    Err(command.exec())
}

fn profile_barrier() -> io::Result<()> {
    let Some(folder) = std::env::var_os("FIXTURE_BARRIER") else { return Ok(()) };
    let folder = Path::new(&folder);
    std::fs::write(folder.join("capture-ready"), b"ready")?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !folder.join("capture-release").exists() {
        if Instant::now() >= deadline {
            return Err(io::Error::other("capture barrier timed out"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(
        clippy::disallowed_methods,
        reason = "standalone fixture inherits unblocked signals from capture and never blocks them"
    )]
    Command::new(program)
}
