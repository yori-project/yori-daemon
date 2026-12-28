//! `yori exec`, `yori file` and `yori put`: run a
//! command, read, write, edit or list files, and put a file next to a
//! terminal, on this machine or another (`--on`), without a
//! terminal of your own. The daemon decides every one; this only asks, and
//! prints what it is told. On another machine the folder you're in here
//! means nothing: an exec runs in that machine's home unless `--cwd`, and
//! a relative path is from there.
//!
//! Each transfer runs on a channel of its own: what the daemon sends is
//! granted back as it is written out, and an upload's bytes go only within
//! the credit the daemon has granted back.

mod exec;

use crate::Conn;
use anyhow::{Context as _, Result, bail};
use bytes::Bytes;
pub use exec::{Exec, exec};
use std::io::{Read as _, Write as _};
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::slice::Chunks;
use yori_proto::{
    self as proto, CHANNEL_CREDIT, ClientMsg, DATA_CHUNK, Entry, EntryKind, FileInfo, MAX_PUT, MAX_WRITE, Replace,
    ServerMsg, Stamp,
};

/// `yori file read`: the file's bytes on stdout (or, with `--json`, what it
/// is and its text).
pub async fn read(mut conn: Conn, path: PathBuf, json: bool) -> Result<()> {
    let path = placed(path, ask_here(&conn))?;
    let (channel, opened) = conn.ask(|id| ClientMsg::ReadFile { id, path }).await?;
    let ServerMsg::Reading { file, .. } = opened else { bail!("unexpected reply {opened:?}") };
    let mut bytes = Vec::new();
    let cut = read_through(&mut conn, channel, json, &mut bytes).await?;
    let _ = conn.send(channel, ClientMsg::Close).await;
    say_read(&file, cut, &bytes, json)
}

/// Read the file's channel to its end: its bytes kept in `bytes` for
/// `--json`, otherwise written out as they come. Whether it was cut.
async fn read_through(conn: &mut Conn, channel: u16, json: bool, bytes: &mut Vec<u8>) -> Result<bool> {
    let cut = loop {
        match next_on(conn, channel).await? {
            ServerMsg::Data(data) => {
                if json {
                    bytes.extend_from_slice(&data);
                } else {
                    std::io::stdout().write_all(&data).context("writing the file out")?;
                }
                grant(conn, channel, proto::credit_for(data.len())).await?;
            }
            ServerMsg::ReadEnded { cut } => break cut,
            ServerMsg::Failed { message, .. } => bail!("{message}"),
            _ => {}
        }
    };
    Ok(cut)
}

/// What is said once the file is read: with `json`, what it is and its
/// text; otherwise whether only its start was read.
fn say_read(file: &FileInfo, cut: bool, bytes: &[u8], json: bool) -> Result<()> {
    if json {
        let mut info = file_json(file);
        info["cut"] = cut.into();
        info["text"] = String::from_utf8_lossy(bytes).into();
        println!("{info}");
    } else {
        std::io::stdout().flush()?;
        if cut {
            eprintln!("yori: {} is bigger than {} MiB; only its start was read", file.path, proto::MAX_READ >> 20);
        }
    }
    Ok(())
}

/// `yori file write`: replace the file with what `from` holds (stdin if
/// not given), only if unchanged since `unchanged` if given.
pub async fn write(
    conn: Conn,
    path: PathBuf,
    from: Option<PathBuf>,
    unchanged: Option<Stamp>,
    json: bool,
) -> Result<()> {
    let bytes = match &from {
        Some(f) => read_at_most(
            std::fs::File::open(f).with_context(|| format!("opening {}", f.display()))?,
            MAX_WRITE,
            "the file",
        )?,
        None => read_at_most(std::io::stdin(), MAX_WRITE, "the input")?,
    };
    let path = placed(path, ask_here(&conn))?;
    let size = bytes.len() as u64;
    let file = upload(conn, |id| ClientMsg::WriteFile { id, path, size, unchanged }, &bytes).await?;
    say_written(&file, json, "wrote");
    Ok(())
}

/// `yori file edit`'s texts: each `--old`, and the `--new` it becomes.
pub struct Edits {
    pub old: Vec<String>,
    pub new: Vec<String>,
}

/// `yori file edit`: each `--old` becomes the `--new` after it, in order,
/// all or none.
pub async fn edit(mut conn: Conn, path: PathBuf, edits: Edits, unchanged: Option<Stamp>, json: bool) -> Result<()> {
    let Edits { old, new } = edits;
    if old.len() != new.len() || old.is_empty() {
        bail!("give each --old its --new, in order: {} --old and {} --new", old.len(), new.len());
    }
    let edits = old.into_iter().zip(new).map(|(old, new)| Replace { old, new }).collect();
    let path = placed(path, ask_here(&conn))?;
    match conn.request(|id| ClientMsg::EditFile { id, path, edits, unchanged }).await? {
        ServerMsg::Edited { file, .. } => say_written(&file, json, "edited"),
        other => bail!("unexpected reply {other:?}"),
    }
    Ok(())
}

/// `yori file ls`: a folder's entries, one a line (kind, size, name).
pub async fn ls(mut conn: Conn, path: PathBuf, json: bool) -> Result<()> {
    let path = placed(path, ask_here(&conn))?;
    let (folder, entries, cut) = match conn.request(|id| ClientMsg::ListFolder { id, path }).await? {
        ServerMsg::Listing { folder, entries, cut, .. } => (folder, entries, cut),
        other => bail!("unexpected reply {other:?}"),
    };
    if json {
        let list: Vec<serde_json::Value> = entries.iter().map(entry_json).collect();
        println!("{}", serde_json::json!({ "folder": folder, "entries": list, "cut": cut }));
        return Ok(());
    }
    for e in &entries {
        let kind = match e.kind {
            EntryKind::File => "file",
            EntryKind::Folder => "folder",
            EntryKind::Other => "other",
        };
        let link = if e.link { " (symlink)" } else { "" };
        println!("{kind}\t{}\t{}{link}", e.size, shown(&e.name));
    }
    if cut {
        eprintln!("yori: {folder} has more than {} entries; only the first are listed", proto::MAX_LISTED);
    }
    Ok(())
}

/// `yori put`: send `file` (stdin for `-`) to a private folder for the
/// terminal at `to`, and print where it landed.
pub async fn put(conn: Conn, file: PathBuf, to: String, name: Option<String>) -> Result<()> {
    let from_stdin = file == Path::new("-");
    let name = match name {
        Some(n) => n,
        None if from_stdin => bail!("say what to call it: --name (it comes from stdin)"),
        None => file.file_name().map(|n| n.to_string_lossy().into_owned()).context("the file has no name")?,
    };
    let bytes = if from_stdin {
        read_at_most(std::io::stdin(), MAX_PUT, "the input")?
    } else {
        read_at_most(
            std::fs::File::open(&file).with_context(|| format!("opening {}", file.display()))?,
            MAX_PUT,
            "the file",
        )?
    };
    let size = bytes.len() as u64;
    let placed = upload(conn, |id| ClientMsg::Put { id, terminal: to, name, size }, &bytes).await?;
    println!("{}", shown(&placed.path));
    Ok(())
}

/// Send the upload `ask` makes, then `bytes` as `Data` within the credit
/// the daemon grants back; the file as it ended up.
async fn upload(mut conn: Conn, ask: impl FnOnce(u64) -> ClientMsg, bytes: &[u8]) -> Result<FileInfo> {
    let (channel, _) = conn.ask(ask).await?;
    let mut credit = i64::from(CHANNEL_CREDIT);
    let mut pieces = bytes.chunks(DATA_CHUNK).peekable();
    let end = loop {
        // Send while the credit allows, then read what the daemon says.
        send_within(&mut conn, channel, &mut pieces, &mut credit).await?;
        match next_on(&mut conn, channel).await? {
            ServerMsg::Credit { bytes } => credit += i64::from(bytes),
            msg if msg.ends_transfer() => break msg,
            _ => {}
        }
    };
    let _ = conn.send(channel, ClientMsg::Close).await;
    match end {
        ServerMsg::Written { file } => Ok(file),
        ServerMsg::Failed { message, .. } => bail!("{message}"),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// Send what of `pieces` the `credit` allows, each one's cost taken from it.
async fn send_within(
    conn: &mut Conn,
    channel: u16,
    pieces: &mut Peekable<Chunks<'_, u8>>,
    credit: &mut i64,
) -> Result<()> {
    while let Some(piece) = pieces.peek() {
        let cost = i64::try_from(proto::credit_for(piece.len())).unwrap_or(i64::MAX);
        if cost > *credit {
            break;
        }
        *credit -= cost;
        conn.send(channel, ClientMsg::Data(Bytes::copy_from_slice(piece))).await?;
        pieces.next();
    }
    Ok(())
}

/// The next message on `channel` (others are passed over); an error on it
/// is an `Err`.
async fn next_on(conn: &mut Conn, channel: u16) -> Result<ServerMsg> {
    loop {
        match conn.recv().await? {
            (c, ServerMsg::Error { message, .. }) if c == channel => bail!(message),
            (c, msg) if c == channel => return Ok(msg),
            _ => {}
        }
    }
}

async fn grant(conn: &mut Conn, channel: u16, bytes: usize) -> Result<()> {
    conn.send(channel, ClientMsg::Credit { bytes: u32::try_from(bytes).unwrap_or(u32::MAX) }).await
}

/// A name or path as printed: every control character escaped (`\n`,
/// `\u{1b}`), so a file's name can't move the cursor or change the screen.
fn shown(name: &str) -> String {
    name.chars().map(|c| if c.is_control() { c.escape_default().to_string() } else { c.to_string() }).collect()
}

/// `path` made absolute against the folder `yori` runs in (the daemon is on
/// this machine), so a relative path means what it does in your shell.
fn absolute(path: PathBuf) -> Result<String> {
    let path =
        if path.is_absolute() { path } else { std::env::current_dir().context("finding this folder")?.join(path) };
    Ok(path.to_string_lossy().into_owned())
}

/// `path` as the daemon is sent it: made absolute here when the daemon is
/// this machine's; as it is for another machine's, whose daemon takes a
/// relative path from its own home.
fn placed(path: PathBuf, here: bool) -> Result<String> {
    match here {
        true => absolute(path),
        false => Ok(path.to_string_lossy().into_owned()),
    }
}

/// The connection is to this machine's daemon.
fn ask_here(conn: &Conn) -> bool {
    conn.on.is_none()
}

/// All of `from`, refused if it has more than `max` bytes.
fn read_at_most(from: impl std::io::Read, max: u64, what: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(max + 1).read_to_end(&mut bytes).with_context(|| format!("reading {what}"))?;
    if bytes.len() as u64 > max {
        bail!("{what} is bigger than {} MiB", max >> 20);
    }
    Ok(bytes)
}

fn file_json(f: &FileInfo) -> serde_json::Value {
    serde_json::json!({
        "path": f.path,
        "size": f.size,
        "modified": { "secs": f.modified.secs, "nanos": f.modified.nanos },
        "mode": format!("{:o}", f.mode),
        "stamp": f.stamp().to_string(),
    })
}

fn entry_json(e: &Entry) -> serde_json::Value {
    let kind = match e.kind {
        EntryKind::File => "file",
        EntryKind::Folder => "folder",
        EntryKind::Other => "other",
    };
    serde_json::json!({ "name": e.name, "kind": kind, "size": e.size, "link": e.link })
}

fn say_written(file: &FileInfo, json: bool, done: &str) {
    if json {
        println!("{}", file_json(file));
    } else {
        println!("{done} {} ({} bytes)", shown(&file.path), file.size);
    }
}

#[cfg(test)]
mod tests;
