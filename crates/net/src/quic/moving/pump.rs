//! The bytes of a connection that can move, between the protocol it
//! carries and whichever stream carries them now.
//!
//! The protocol reads and writes a pipe that never breaks. Two tasks pass
//! what goes through it: one takes what the protocol writes, keeps every
//! byte until the other end says it has delivered it ([`Frame::Ack`]),
//! and writes it in [`Frame::Data`] with where in the protocol it is; the
//! other reads frames and gives the protocol the bytes it doesn't have
//! yet, counting them. When a connection on another path takes the old
//! one's place, the reading moves to the new stream ([`Pump::stop_reading`],
//! [`Pump::go_on`]) and the writing goes on there from the first byte the
//! other end lacks: nothing is lost, even what was on its way on a path
//! that died, and what comes twice is passed over, so a move that is
//! begun and given up costs nothing.
//!
//! A stream that ends or breaks waits for a move. One that carries what
//! no stream of a moving connection carries (a frame that can't be read,
//! bytes past a gap, an acknowledgement of bytes never sent) is broken
//! ([`Pump::broken`]): its connection is over.

use super::frame::{Frame, Framed, MOST_DATA};
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream};
use tokio::sync::{Notify, mpsc, oneshot, watch};

/// How many bytes of the protocol are kept for the other end at most
/// before the protocol's writes wait: what it hasn't said it delivered.
const KEPT: usize = 16 << 20;

/// How many bytes are delivered between two acknowledgements.
const ACK_EVERY: u64 = 64 << 10;

/// The pipe's buffer each way.
const PIPE: usize = 64 << 10;

/// A stream's halves, as the pump writes to and reads from them, each in
/// the major of the connection it is on.
pub(crate) type Writer = Framed<Box<dyn AsyncWrite + Send + Unpin>>;
pub(crate) type Reader = Framed<Box<dyn AsyncRead + Send + Unpin>>;

/// One connection's pump: what moves it from stream to stream. Dropping
/// it ends both tasks, and with them the pipe.
pub(crate) struct Pump {
    to_out: mpsc::UnboundedSender<Out>,
    to_in: mpsc::UnboundedSender<In>,
    shared: Arc<Shared>,
    tasks: [tokio::task::JoinHandle<()>; 2],
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop();
    }
}

enum Out {
    /// Write on `writer` from now on, from the other end's byte `from`.
    GoOn { writer: Writer, from: u64 },
}

enum In {
    /// Read no more from the stream: how many bytes were delivered.
    Stop(oneshot::Sender<u64>),
    /// Read `reader` from now on.
    Read(Reader),
}

/// What the two tasks share.
#[derive(Default)]
struct Shared {
    out: Mutex<Outgoing>,
    /// The outgoing task has something to do: an acknowledgement is due,
    /// or room was made.
    wake: Notify,
    /// Why the stream broke, once it has.
    broken: watch::Sender<Option<String>>,
    /// The protocol wrote its last, and the other end delivered all of it.
    all_delivered: watch::Sender<bool>,
}

/// What this end has written and the other end hasn't delivered.
#[derive(Default)]
struct Outgoing {
    /// The offset of `kept`'s first byte: what the other end delivered.
    base: u64,
    kept: VecDeque<u8>,
    /// The protocol wrote its last.
    finished: bool,
    /// What this end has delivered, and last said it had.
    delivered: u64,
    said_delivered: u64,
    /// The other end wrote its last: everything this end delivered is to
    /// be acknowledged at once, not at the next [`ACK_EVERY`].
    other_finished: bool,
}

impl Pump {
    /// The pump of a connection whose stream is `writer` and `reader` now:
    /// and the protocol's end of the pipe.
    pub(crate) fn start(writer: Writer, reader: Reader) -> (Pump, DuplexStream) {
        let (protocol, ours) = tokio::io::duplex(PIPE);
        let (from_protocol, to_protocol) = tokio::io::split(ours);
        let shared = Arc::new(Shared::default());
        let (to_out, outs) = mpsc::unbounded_channel();
        let (to_in, ins) = mpsc::unbounded_channel();
        let outgoing = tokio::spawn(outgoing(Some(writer), from_protocol, shared.clone(), outs));
        let incoming = tokio::spawn(incoming(Some(reader), to_protocol, shared.clone(), ins));
        (Pump { to_out, to_in, shared, tasks: [outgoing, incoming] }, protocol)
    }

    /// How many of the other end's bytes have been delivered so far.
    pub(crate) fn delivered(&self) -> u64 {
        self.shared.out.lock().unwrap().delivered
    }

    /// Stop reading the stream: how many of the other end's bytes have
    /// been delivered. `None`: the pump is over.
    pub(crate) async fn stop_reading(&self) -> Option<u64> {
        let (tell, told) = oneshot::channel();
        self.to_in.send(In::Stop(tell)).ok()?;
        told.await.ok()
    }

    /// Stop both tasks: the pipe closes.
    pub(crate) fn stop(&self) {
        self.tasks.iter().for_each(tokio::task::JoinHandle::abort);
    }

    /// Carry on over `writer` and `reader`, the other end having delivered
    /// `delivered` of this end's bytes: an acknowledgement, which breaks
    /// the stream if it is more than this end wrote.
    pub(crate) fn go_on(&self, writer: Writer, reader: Reader, delivered: u64) {
        if let Err(why) = self.shared.acked(delivered) {
            return self.shared.breaks(why);
        }
        let _ = self.to_out.send(Out::GoOn { writer, from: delivered });
        let _ = self.to_in.send(In::Read(reader));
    }

    /// Why the stream broke, once it has: what it carried that no stream
    /// of a moving connection does.
    pub(crate) fn broken(&self) -> watch::Receiver<Option<String>> {
        self.shared.broken.subscribe()
    }

    /// Whether the protocol wrote its last and the other end delivered all
    /// of it, its last message among it: what a stream's holder waits for
    /// before a close that would take what is undelivered with it (#231).
    pub(crate) fn all_delivered(&self) -> watch::Receiver<bool> {
        self.shared.all_delivered.subscribe()
    }
}

/// Take what the protocol writes, keep it, and write it to the stream;
/// and the acknowledgements due.
async fn outgoing(
    mut writer: Option<Writer>,
    mut protocol: tokio::io::ReadHalf<DuplexStream>,
    shared: Arc<Shared>,
    mut commands: mpsc::UnboundedReceiver<Out>,
) {
    let mut next = 0u64;
    let mut buf = vec![0u8; MOST_DATA];
    loop {
        let frame = writer.as_ref().and_then(|_| shared.next_frame(&mut next));
        if let (Some(frame), Some(stream)) = (frame, writer.as_mut()) {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Out::GoOn { writer: new, from }) => (writer, next) = (Some(new), from),
                    None => return,
                },
                written = stream.write(frame) => if written.is_err() { writer = None },
            }
            continue;
        }
        let room = !shared.is_full();
        tokio::select! {
            command = commands.recv() => match command {
                Some(Out::GoOn { writer: new, from }) => (writer, next) = (Some(new), from),
                None => return,
            },
            read = protocol.read(&mut buf), if room && !shared.finished() => shared.wrote(&buf[..read.unwrap_or(0)]),
            _ = shared.wake.notified() => {}
        }
    }
}

/// Read frames from the stream, giving the protocol its bytes, until the
/// stream breaks or the protocol is gone.
async fn incoming(
    mut reader: Option<Reader>,
    mut protocol: tokio::io::WriteHalf<DuplexStream>,
    shared: Arc<Shared>,
    mut commands: mpsc::UnboundedReceiver<In>,
) {
    loop {
        let Some(stream) = reader.as_mut() else {
            match commands.recv().await {
                Some(command) => reader = obey(command, reader, &shared),
                None => return,
            }
            continue;
        };
        let frame = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => {
                    reader = obey(command, reader, &shared);
                    continue;
                }
                None => return,
            },
            frame = stream.read() => frame,
        };
        match frame {
            Ok(None) => {}
            Ok(Some(frame)) => match shared.heard(frame, &mut protocol).await {
                Heard::Carried => {}
                Heard::ProtocolGone => return,
                Heard::Broken(why) => return shared.breaks(why),
            },
            Err(e) if e.kind() == ErrorKind::InvalidData => return shared.breaks(e.to_string()),
            // A stream that ended or broke: read no more of it until a
            // move gives another.
            Err(_) => reader = None,
        }
    }
}

/// Do what was asked of the incoming task: the stream it reads now.
fn obey(command: In, reader: Option<Reader>, shared: &Shared) -> Option<Reader> {
    match command {
        In::Stop(tell) => {
            let _ = tell.send(shared.out.lock().unwrap().delivered);
            None
        }
        In::Read(new) => Some(new).or(reader),
    }
}

/// What became of a frame read.
enum Heard {
    Carried,
    /// The protocol's end of the pipe is gone: nobody reads.
    ProtocolGone,
    Broken(String),
}

impl Shared {
    /// Act on `frame`, giving the protocol the bytes it hasn't had.
    async fn heard(&self, frame: Frame, protocol: &mut tokio::io::WriteHalf<DuplexStream>) -> Heard {
        match frame {
            Frame::Data { at, bytes } => {
                let fresh = match self.fresh(at, bytes.len()) {
                    Ok(fresh) => fresh,
                    Err(why) => return Heard::Broken(why),
                };
                if protocol.write_all(&bytes[fresh..]).await.is_err() {
                    return Heard::ProtocolGone;
                }
                self.delivered((bytes.len() - fresh) as u64);
                Heard::Carried
            }
            Frame::Ack(delivered) => self.acked(delivered).map_or_else(Heard::Broken, |()| Heard::Carried),
            Frame::Finish { at } => {
                let delivered = self.out.lock().unwrap().delivered;
                if at != delivered {
                    return Heard::Broken(format!("it finished at byte {at} with {delivered} delivered"));
                }
                drop(protocol.shutdown().await);
                self.out.lock().unwrap().other_finished = true;
                self.wake.notify_one();
                Heard::Carried
            }
            other => Heard::Broken(format!("{other:?} came where the protocol's bytes go")),
        }
    }

    /// Where the bytes not yet delivered start in a data frame of `len`
    /// bytes at `at`; an error for one past a gap.
    fn fresh(&self, at: u64, len: usize) -> Result<usize, String> {
        let delivered = self.out.lock().unwrap().delivered;
        if at > delivered {
            return Err(format!("bytes from {at} came with {delivered} delivered"));
        }
        Ok(usize::try_from(delivered - at).map_or(len, |had| had.min(len)))
    }

    /// The stream broke for `why`.
    fn breaks(&self, why: String) {
        self.broken.send_replace(Some(why));
    }

    /// The protocol wrote `bytes`; none, its last.
    fn wrote(&self, bytes: &[u8]) {
        let mut out = self.out.lock().unwrap();
        if bytes.is_empty() {
            out.finished = true;
        }
        out.kept.extend(bytes);
        self.all_delivered.send_replace(out.finished && out.kept.is_empty());
    }

    fn is_full(&self) -> bool {
        self.out.lock().unwrap().kept.len() >= KEPT
    }

    fn finished(&self) -> bool {
        self.out.lock().unwrap().finished
    }

    /// The next frame to write, `next` being the offset of the next byte:
    /// an acknowledgement that is due, else data, else the finish once
    /// everything has gone.
    fn next_frame(&self, next: &mut u64) -> Option<Frame> {
        let mut out = self.out.lock().unwrap();
        let all_said = out.other_finished && out.delivered > out.said_delivered;
        if out.delivered >= out.said_delivered + ACK_EVERY || all_said {
            out.said_delivered = out.delivered;
            return Some(Frame::Ack(out.delivered));
        }
        // What the other end acknowledged it has, whatever a move said.
        *next = (*next).max(out.base);
        let end = out.base + out.kept.len() as u64;
        let from = *next;
        if from < end {
            let skip = (from - out.base) as usize;
            let take = ((end - from) as usize).min(MOST_DATA);
            let bytes: Vec<u8> = out.kept.range(skip..skip + take).copied().collect();
            *next = from + take as u64;
            return Some(Frame::Data { at: from, bytes });
        }
        if out.finished && *next == end {
            *next = end + 1;
            return Some(Frame::Finish { at: end });
        }
        None
    }

    /// `count` more of the other end's bytes were delivered.
    fn delivered(&self, count: u64) {
        let due = {
            let mut out = self.out.lock().unwrap();
            out.delivered += count;
            out.delivered >= out.said_delivered + ACK_EVERY
        };
        if due {
            self.wake.notify_one();
        }
    }

    /// The other end has delivered everything before `delivered`; an
    /// error if that is more than this end wrote.
    fn acked(&self, delivered: u64) -> Result<(), String> {
        let mut out = self.out.lock().unwrap();
        let end = out.base + out.kept.len() as u64;
        if delivered > end {
            return Err(format!("it acknowledged {delivered} bytes of {end} written"));
        }
        if delivered > out.base {
            let gone = (delivered - out.base) as usize;
            out.kept.drain(..gone);
            out.base = delivered;
            self.all_delivered.send_replace(out.finished && out.kept.is_empty());
            drop(out);
            self.wake.notify_one();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
