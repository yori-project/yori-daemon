//! What a transfer's channel carries each way: an upload's bytes and the
//! credit back, a read's bytes, an exec's output, and the one message
//! that ends each.

use super::super::answers::{refusal_of, wire_refusal};
use super::super::areas::Taken;
use super::facts::{file_of, wire_file};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ExecEnd, ServerMsg, Stream};
use anyhow::{Result, bail};
use bytes::Bytes;
use wire::exec_output::Stream as WireStream;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(_id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::UploadBytes(b) => Taken::Mine(Ok(ClientMsg::Data(Bytes::from(b.bytes)))),
        other => Taken::Not(other),
    }
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    match msg {
        ClientMsg::Data(bytes) => Some(ToDaemon::UploadBytes(wire::UploadBytes { bytes: bytes.to_vec() })),
        _ => None,
    }
}

pub(super) fn told(_id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::ExecOutput(o) => {
            stream_of(o.stream).map(|stream| ServerMsg::ExecOutput { stream, bytes: o.bytes.into() })
        }
        FromDaemon::ReadBytes(b) => Ok(ServerMsg::Data(Bytes::from(b.bytes))),
        FromDaemon::UploadCredit(c) => Ok(ServerMsg::Credit { bytes: c.bytes }),
        FromDaemon::ExecEnded(e) => Ok(ServerMsg::ExecEnded(ExecEnd {
            code: e.code,
            signal: e.signal,
            timed_out: e.timed_out,
            stdout_cut: e.stdout_cut,
            stderr_cut: e.stderr_cut,
        })),
        FromDaemon::ReadEnded(r) => Ok(ServerMsg::ReadEnded { cut: r.cut }),
        FromDaemon::Written(w) => file_of(w.file).map(|file| ServerMsg::Written { file }),
        FromDaemon::Failed(f) => {
            // A reason a later release added is still told in its words.
            let refusal = f.refusal.and_then(|refusal| refusal_of(refusal).ok());
            Ok(ServerMsg::Failed { message: f.message, refusal })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

/// Which output an exec's bytes came from: one this build doesn't know
/// refuses the message, since its bytes would be shown as another's.
fn stream_of(number: i32) -> Result<Stream> {
    match WireStream::try_from(number) {
        Ok(WireStream::Stdout) => Ok(Stream::Stdout),
        Ok(WireStream::Stderr) => Ok(Stream::Stderr),
        Ok(WireStream::Unspecified) => bail!("which output the bytes came from is missing"),
        Err(_) => bail!("output {number} isn't one this release knows"),
    }
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::ExecOutput { stream, bytes } => {
            FromDaemon::ExecOutput(wire::ExecOutput { stream: wire_stream(*stream).into(), bytes: bytes.to_vec() })
        }
        ServerMsg::Data(bytes) => FromDaemon::ReadBytes(wire::ReadBytes { bytes: bytes.to_vec() }),
        ServerMsg::Credit { bytes } => FromDaemon::UploadCredit(wire::UploadCredit { bytes: *bytes }),
        ServerMsg::ExecEnded(e) => FromDaemon::ExecEnded(wire::ExecEnded {
            code: e.code,
            signal: e.signal,
            timed_out: e.timed_out,
            stdout_cut: e.stdout_cut,
            stderr_cut: e.stderr_cut,
        }),
        ServerMsg::ReadEnded { cut } => FromDaemon::ReadEnded(wire::ReadEnded { cut: *cut }),
        ServerMsg::Written { file } => FromDaemon::Written(wire::Written { file: Some(wire_file(file)) }),
        ServerMsg::Failed { message, refusal } => FromDaemon::Failed(wire::TransferFailed {
            message: message.clone(),
            refusal: refusal.as_ref().map(wire_refusal),
        }),
        _ => return None,
    })
}

fn wire_stream(stream: Stream) -> WireStream {
    match stream {
        Stream::Stdout => WireStream::Stdout,
        Stream::Stderr => WireStream::Stderr,
    }
}
