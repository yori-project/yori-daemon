use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

fn main() -> io::Result<()> {
    let home = std::env::var_os("YORI_HOME").ok_or_else(|| io::Error::other("missing fixture home"))?;
    let shell = std::env::var_os("SHELL").ok_or_else(|| io::Error::other("missing fixture shell"))?;
    std::fs::write(PathBuf::from(home).join("fixture-shell-selected"), shell.as_bytes())
}
