//! A holder of legacy, as 0.1.1 and older ran them, for a daemon to adopt:
//! it writes no major file and speaks legacy's frames at its revision.

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::UnixListener;
use tokio::sync::mpsc::UnboundedSender;
use yori_proto::holder as hp;
use yori_proto::legacy::holder as legacy;
use yori_proto::{recv, send};

/// What its one terminal printed first.
pub const READY: &str = "legacy-ready ";

/// The code its terminal exits with once killed.
pub const EXIT_CODE: u32 = 3;

/// The instance [`serve`] says in its hello.
pub const INSTANCE: u64 = 41;

/// Its hello at `revision`, as build `build`.
pub fn hello(revision: u32, build: &str, instance: u64) -> legacy::Hello {
    legacy::Hello {
        generation: legacy::GENERATION,
        revision,
        version: "0.1.1".into(),
        build: build.into(),
        pid: 1,
        instance,
    }
}

/// Terminal `id`, the address `name`, running `command`, with `end` bytes
/// of output so far.
pub fn held(id: u64, name: &str, command: &str, end: u64) -> legacy::Held {
    legacy::Held {
        id,
        name: name.into(),
        command: command.into(),
        pid: 1,
        cols: 80,
        rows: 24,
        start: 0,
        end,
        exited: None,
    }
}

/// Hold one terminal, 1 at the address `name`, at `revision`, for every
/// daemon that connects in turn, until one forgets it. Its output is
/// [`READY`], then each input echoed as `echo:<input>` and each resize as
/// `resized-<cols>x<rows>` on a line of its own, so however many a daemon
/// sends, none wraps or covers what a test looks for; killed, it exits with [`EXIT_CODE`]. Every
/// message a daemon sends it goes to `said`.
pub async fn serve(listener: UnixListener, revision: u32, name: String, said: UnboundedSender<legacy::ToHolder>) {
    serve_program(listener, revision, name, 1, said).await;
}

/// [`serve`], its terminal's program being process `pid`, as it lists it.
pub async fn serve_program(
    listener: UnixListener,
    revision: u32,
    name: String,
    pid: u32,
    said: UnboundedSender<legacy::ToHolder>,
) {
    let mut terminal = Terminal { name, pid, output: READY.as_bytes().to_vec(), exited: None };
    while let Ok((stream, _)) = listener.accept().await {
        let (r, w) = stream.into_split();
        let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
        if let Ok(Ended::Forgotten) = terminal.serve(&mut rd, &mut wr, revision, &said).await {
            return;
        }
    }
}

/// The terminal it holds, across daemons.
struct Terminal {
    name: String,
    pid: u32,
    output: Vec<u8>,
    exited: Option<Option<u32>>,
}

/// How a daemon's connection ended.
enum Ended {
    /// It forgot the terminal: the holder is done.
    Forgotten,
    HungUp,
}

const ID: u64 = 1;

impl Terminal {
    /// One daemon's connection: hellos, the terminal list, then what it asks.
    async fn serve<R, W>(
        &mut self,
        rd: &mut hp::Reader<R>,
        wr: &mut hp::Writer<W>,
        revision: u32,
        said: &UnboundedSender<legacy::ToHolder>,
    ) -> anyhow::Result<Ended>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let Some(_) = recv::<_, legacy::Hello>(rd).await? else { return Ok(Ended::HungUp) };
        send(wr, &hello(revision, "legacyholder", INSTANCE)).await?;
        let listed =
            legacy::Held { exited: self.exited, pid: self.pid, ..held(ID, &self.name, "legacy-program", self.end()) };
        send(wr, &legacy::FromHolder::Terminals(vec![listed])).await?;
        if revision >= 9 {
            let folder = legacy::StartedFolder { id: ID, folder: Some("/legacy".into()) };
            send(wr, &legacy::FromHolder::StartedFolders(vec![folder])).await?;
        }
        if revision >= 3 {
            let cap = legacy::ProcessCap::None { why: "a holder in a test".into() };
            send(wr, &legacy::FromHolder::Limits(legacy::Limits { cap, terminals: vec![] })).await?;
        }
        while let Some(msg) = recv::<_, legacy::ToHolder>(rd).await? {
            let _ = said.send(msg.clone());
            let Some(replies) = self.answer(msg, revision) else { return Ok(Ended::Forgotten) };
            for reply in replies {
                send(wr, &reply).await?;
            }
        }
        Ok(Ended::HungUp)
    }

    /// What it says to `msg`; `None`: it was forgotten.
    fn answer(&mut self, msg: legacy::ToHolder, revision: u32) -> Option<Vec<legacy::FromHolder>> {
        let replies = match msg {
            legacy::ToHolder::Forget { .. } => return None,
            legacy::ToHolder::Watch { from, .. } => {
                let at = from.min(self.end());
                let bytes = self.output[usize::try_from(at).unwrap()..].to_vec();
                let exit = self.exited.map(|code| legacy::FromHolder::Exited { id: ID, code });
                [Some(legacy::FromHolder::Output { id: ID, at, bytes })].into_iter().chain([exit]).flatten().collect()
            }
            legacy::ToHolder::Input { bytes, .. } => {
                let mut replies = vec![self.print(&[b"echo:", &bytes[..]].concat())];
                if revision >= 6 {
                    replies.push(legacy::FromHolder::Wrote { id: ID, bytes: bytes.len() as u64 });
                }
                replies
            }
            legacy::ToHolder::Resize { cols, rows, .. } => {
                vec![self.print(format!("\r\nresized-{cols}x{rows}\r\n").as_bytes())]
            }
            legacy::ToHolder::Kill { .. } => {
                self.exited = Some(Some(EXIT_CODE));
                vec![legacy::FromHolder::Exited { id: ID, code: Some(EXIT_CODE) }]
            }
            _ => vec![],
        };
        Some(replies)
    }

    /// Its program prints `bytes`.
    fn print(&mut self, bytes: &[u8]) -> legacy::FromHolder {
        let at = self.end();
        self.output.extend(bytes);
        legacy::FromHolder::Output { id: ID, at, bytes: bytes.to_vec() }
    }

    fn end(&self) -> u64 {
        self.output.len() as u64
    }
}
