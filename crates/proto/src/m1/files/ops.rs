//! Wire encoding for `file-ops` requests and answers (`FileOpAsk` / `FileOpTold`).

use super::super::areas::Taken;
use super::facts::{file_of, wire_file};
use crate::file_ops::{FileOpAsk, FileOpTold};
use crate::utf8_bytes::text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::Result;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::CreateFile(c) => path_of(c.path).map(|path| FileOpAsk::CreateFile { id, path }),
        ToDaemon::CreateFolder(c) => {
            path_of(c.path).map(|path| FileOpAsk::CreateFolder { id, path, parents: c.parents })
        }
        ToDaemon::RenamePath(r) => rename_of(id, r),
        ToDaemon::DeletePath(d) => {
            path_of(d.path).map(|path| FileOpAsk::DeletePath { id, path, recursive: d.recursive })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read.map(ClientMsg::FileOp))
}

fn rename_of(id: u64, r: wire::RenamePath) -> Result<FileOpAsk> {
    Ok(FileOpAsk::RenamePath {
        id,
        from: text_of_bytes("the source path", r.from)?,
        to: text_of_bytes("the destination path", r.to)?,
    })
}

fn path_of(path: Vec<u8>) -> Result<String> {
    text_of_bytes("the path", path)
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let ClientMsg::FileOp(op) = msg else { return None };
    Some(match op {
        FileOpAsk::CreateFile { path, .. } => {
            ToDaemon::CreateFile(wire::CreateFile { path: path.clone().into_bytes() })
        }
        FileOpAsk::CreateFolder { path, parents, .. } => {
            ToDaemon::CreateFolder(wire::CreateFolder { path: path.clone().into_bytes(), parents: *parents })
        }
        FileOpAsk::RenamePath { from, to, .. } => {
            ToDaemon::RenamePath(wire::RenamePath { from: from.clone().into_bytes(), to: to.clone().into_bytes() })
        }
        FileOpAsk::DeletePath { path, recursive, .. } => {
            ToDaemon::DeletePath(wire::DeletePath { path: path.clone().into_bytes(), recursive: *recursive })
        }
        FileOpAsk::ReadFile { path, max_bytes, .. } => {
            ToDaemon::ReadFile(wire::ReadFile { path: path.clone().into_bytes(), max_bytes: Some(*max_bytes) })
        }
        FileOpAsk::WriteFileNew { path, size, .. } => ToDaemon::WriteFile(wire::WriteFile {
            path: path.clone().into_bytes(),
            size: *size,
            unchanged: None,
            create_new: true,
        }),
    })
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::CreatedFile(c) => file_of(c.file).map(|file| FileOpTold::CreatedFile { id, file }),
        FromDaemon::CreatedFolder(c) => path_of(c.path).map(|path| FileOpTold::CreatedFolder { id, path }),
        FromDaemon::RenamedPath(r) => path_of(r.path).map(|path| FileOpTold::RenamedPath { id, path }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read.map(ServerMsg::FileOp))
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let ServerMsg::FileOp(op) = msg else { return None };
    Some(match op {
        FileOpTold::CreatedFile { file, .. } => {
            FromDaemon::CreatedFile(wire::CreatedFile { file: Some(wire_file(file)) })
        }
        FileOpTold::CreatedFolder { path, .. } => {
            FromDaemon::CreatedFolder(wire::CreatedFolder { path: path.clone().into_bytes() })
        }
        FileOpTold::RenamedPath { path, .. } => {
            FromDaemon::RenamedPath(wire::RenamedPath { path: path.clone().into_bytes() })
        }
    })
}
