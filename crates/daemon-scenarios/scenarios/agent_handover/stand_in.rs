use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::Command;

#[cfg(test)]
#[path = "stand_in_tests.rs"]
mod tests;

const MARK: u8 = 4;
const REPLACE: u8 = 28;
const MAX_RECEIPT: usize = 64 * 1024 + 64;
const OPEN: &[u8] = b"\x1b[200~";
const CLOSE: &[u8] = b"\x1b[201~";

fn main() -> io::Result<()> {
    let receipt = std::env::args_os().nth(1).map(PathBuf::from).ok_or_else(|| io::Error::other("missing receipt"))?;
    let folder = std::env::current_dir()?;
    if std::env::args_os().count() != 2 {
        return Err(io::Error::other("unexpected fixture arguments"));
    }
    let metadata = receipt.with_extension("metadata");
    let mut captured = File::create(receipt)?;
    mode(&["raw", "-echo"])?;
    print!("\x1b[?2004hfolder [{}]\r\nfixture-pid {}\r\nhandover-ready\r\n", folder.display(), std::process::id());
    io::stdout().flush()?;
    let mut received = Vec::new();
    let mut byte = [0_u8];
    while io::stdin().read(&mut byte)? != 0 {
        captured.write_all(&byte)?;
        if received.len() == MAX_RECEIPT {
            return Err(io::Error::other("fixture receipt limit exceeded"));
        }
        received.push(byte[0]);
        match byte[0] {
            MARK => {
                record_checks(&metadata, &received)?;
                print!("received {} bytes\r\n", received.len());
                io::stdout().flush()?;
            }
            REPLACE => {
                mode(&["sane"])?;
                return Err(Command::new("/bin/sh").arg("-i").env("PS1", "replacement-shell-ready ").exec());
            }
            _ => {}
        }
    }
    Ok(())
}

fn record_checks(metadata: &std::path::Path, received: &[u8]) -> io::Result<()> {
    let Some(brief) = received_brief(received) else {
        return std::fs::write(metadata, "brief_seen=false\n");
    };
    let in_arguments = contains_brief(std::env::args_os(), brief);
    let in_environment = contains_brief(std::env::vars_os().map(|(_, value)| value), brief);
    std::fs::write(
        metadata,
        format!("brief_seen=true\nbrief_in_arguments={in_arguments}\nbrief_in_environment={in_environment}\n"),
    )
}

fn received_brief(received: &[u8]) -> Option<&[u8]> {
    let start = received.windows(OPEN.len()).position(|window| window == OPEN)? + OPEN.len();
    let tail = &received[start..];
    let end = tail.windows(CLOSE.len()).position(|window| window == CLOSE)?;
    (end > 0).then_some(&tail[..end])
}

fn contains_brief(mut values: impl Iterator<Item = std::ffi::OsString>, brief: &[u8]) -> bool {
    values.any(|value| value.as_bytes().windows(brief.len()).any(|window| window == brief))
}

fn mode(arguments: &[&str]) -> io::Result<()> {
    if !Command::new("stty").args(arguments).status()?.success() {
        return Err(io::Error::other("stty failed"));
    }
    Ok(())
}
