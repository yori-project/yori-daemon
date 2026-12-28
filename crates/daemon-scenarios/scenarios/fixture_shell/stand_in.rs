use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::Command;

fn main() -> io::Result<()> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if arguments.first().is_some_and(|argument| argument == "-l") {
        return capture(&arguments);
    }
    let error = Command::new("/bin/sh").arg("-i").env_remove("ENV").env_remove("BASH_ENV").exec();
    Err(error)
}

fn capture(arguments: &[OsString]) -> io::Result<()> {
    let runs_its_arguments = |script: &OsString| script.to_string_lossy().ends_with("exec \"$@\"");
    if arguments.len() < 5 || arguments[1] != "-c" || !runs_its_arguments(&arguments[2]) || arguments[3] != "bash" {
        return Err(io::Error::other("unexpected fixture login arguments"));
    }
    if checked_capture(&arguments[4..]) {
        std::fs::write(std::env::current_dir()?.join("fixture-login-captured"), b"captured")?;
    }
    let error = Command::new(&arguments[4])
        .args(&arguments[5..])
        .env_remove("ENV")
        .env_remove("BASH_ENV")
        .env("YORI_SCENARIO_LOGIN_CAPTURE", "captured")
        .exec();
    Err(error)
}

fn checked_capture(arguments: &[OsString]) -> bool {
    arguments.iter().map(|argument| argument.as_os_str()).eq([
        "/bin/sh",
        "-c",
        "/usr/bin/env -0 >&3 && printf '\\000' >&3",
    ]
    .map(std::ffi::OsStr::new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_checked_capture_payload_marks_capture() {
        let capture = ["/bin/sh", "-c", "/usr/bin/env -0 >&3 && printf '\\000' >&3"].map(OsString::from);
        assert!(checked_capture(&capture));
        assert!(!checked_capture(&["/usr/bin/env".into()]));
        assert!(!checked_capture(&["/bin/sh".into(), "-c".into(), "echo ready".into()]));
        assert!(!checked_capture(&capture[..2]));
        let extended = capture.into_iter().chain([OsString::from("extra")]).collect::<Vec<_>>();
        assert!(!checked_capture(&extended));
    }
}
