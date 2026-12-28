//! Exec, files and put's requests, on channel 0, and what answers each:
//! an edit's file, a folder's listing, and what opens a transfer's
//! channel.

use super::super::areas::Taken;
use super::facts::{file_of, listing_of, replace_of, stamp_of, wire_file, wire_listing, wire_replace, wire_stamp};
use crate::utf8_bytes::{bytes_of_texts, maybe_text_of_bytes, text_of_bytes, texts_of_bytes, variable_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::Result;
use bytes::Bytes;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Exec(e) => exec_of(id, e),
        ToDaemon::ReadFile(r) => read_of(id, r),
        ToDaemon::WriteFile(w) => write_of(id, w),
        ToDaemon::EditFile(e) => edit_of(id, e),
        ToDaemon::ListFolder(l) => path_of(l.path).map(|path| ClientMsg::ListFolder { id, path }),
        ToDaemon::Put(p) => text_of_bytes("the file's name", p.name).map(|name| ClientMsg::Put {
            id,
            terminal: p.terminal,
            name,
            size: p.size,
        }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn exec_of(id: u64, e: wire::Exec) -> Result<ClientMsg> {
    Ok(ClientMsg::Exec {
        id,
        argv: texts_of_bytes("an argument", e.argv)?,
        cwd: maybe_text_of_bytes("the working folder", e.cwd)?,
        env: e.env.into_iter().map(|v| variable_of(v.name, v.value)).collect::<Result<_>>()?,
        stdin: e.stdin.map(Bytes::from),
        timeout: e.timeout,
    })
}

fn read_of(id: u64, r: wire::ReadFile) -> Result<ClientMsg> {
    let path = path_of(r.path)?;
    Ok(match r.max_bytes {
        Some(max_bytes) => ClientMsg::FileOp(crate::file_ops::FileOpAsk::ReadFile { id, path, max_bytes }),
        None => ClientMsg::ReadFile { id, path },
    })
}

fn write_of(id: u64, w: wire::WriteFile) -> Result<ClientMsg> {
    let path = path_of(w.path)?;
    if w.create_new {
        if w.unchanged.is_some() {
            anyhow::bail!("create_new and unchanged cannot both be set");
        }
        return Ok(ClientMsg::FileOp(crate::file_ops::FileOpAsk::WriteFileNew { id, path, size: w.size }));
    }
    Ok(ClientMsg::WriteFile { id, path, size: w.size, unchanged: stamp_of(w.unchanged)? })
}

fn edit_of(id: u64, e: wire::EditFile) -> Result<ClientMsg> {
    Ok(ClientMsg::EditFile {
        id,
        path: path_of(e.path)?,
        edits: e.edits.into_iter().map(replace_of).collect::<Result<_>>()?,
        unchanged: stamp_of(e.unchanged)?,
    })
}

/// The file or folder a request names.
fn path_of(path: Vec<u8>) -> Result<String> {
    text_of_bytes("the path", path)
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Exec { argv, cwd, env, stdin, timeout, .. } => ToDaemon::Exec(wire::Exec {
            argv: bytes_of_texts(argv),
            cwd: cwd.clone().map(String::into_bytes),
            env: env
                .iter()
                .map(|(name, value)| wire::exec::Variable {
                    name: name.clone().into_bytes(),
                    value: value.clone().into_bytes(),
                })
                .collect(),
            stdin: stdin.as_ref().map(|s| s.to_vec()),
            timeout: *timeout,
        }),
        ClientMsg::ReadFile { path, .. } => {
            ToDaemon::ReadFile(wire::ReadFile { path: path.clone().into_bytes(), max_bytes: None })
        }
        ClientMsg::WriteFile { path, size, unchanged, .. } => ToDaemon::WriteFile(wire::WriteFile {
            path: path.clone().into_bytes(),
            size: *size,
            unchanged: unchanged.map(wire_stamp),
            create_new: false,
        }),
        ClientMsg::EditFile { path, edits, unchanged, .. } => ToDaemon::EditFile(wire::EditFile {
            path: path.clone().into_bytes(),
            edits: edits.iter().map(wire_replace).collect(),
            unchanged: unchanged.map(wire_stamp),
        }),
        ClientMsg::ListFolder { path, .. } => {
            ToDaemon::ListFolder(wire::ListFolder { path: path.clone().into_bytes() })
        }
        ClientMsg::Put { terminal, name, size, .. } => {
            ToDaemon::Put(wire::Put { terminal: terminal.clone(), name: name.clone().into_bytes(), size: *size })
        }
        _ => return None,
    })
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Edited(e) => file_of(e.file).map(|file| ServerMsg::Edited { id, file }),
        FromDaemon::Listing(l) => listing_of(id, l),
        FromDaemon::ExecStarted(_) => Ok(ServerMsg::ExecStarted { id }),
        FromDaemon::Reading(r) => file_of(r.file).map(|file| ServerMsg::Reading { id, file }),
        FromDaemon::Ready(_) => Ok(ServerMsg::Ready { id }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Edited { file, .. } => FromDaemon::Edited(wire::Edited { file: Some(wire_file(file)) }),
        ServerMsg::Listing { folder, entries, cut, .. } => FromDaemon::Listing(wire_listing(folder, entries, *cut)),
        ServerMsg::ExecStarted { .. } => FromDaemon::ExecStarted(wire::ExecStarted {}),
        ServerMsg::Reading { file, .. } => FromDaemon::Reading(wire::Reading { file: Some(wire_file(file)) }),
        ServerMsg::Ready { .. } => FromDaemon::Ready(wire::Ready {}),
        _ => return None,
    })
}
