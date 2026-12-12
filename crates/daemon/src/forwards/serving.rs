//! A forward's listeners served: each TCP connection a program makes to
//! one is carried to the forward's port on its machine, over the
//! machine's forward connection, on a task the forward owns, so stopping
//! the forward ends them all.

use super::held::{At, Listening};
use super::to_machine::ToMachine;
use crate::{Daemon, TaskGuard};
use futures_util::future::select_all;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::JoinSet;
use yori_net::quic::forward::{Refusal, carry};

/// How long a forward waits to accept again after its listener failed
/// for want of what the system has to spare: long enough that the loop
/// never spins, short enough that a program here barely notices.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(250);

impl Daemon {
    /// Serve the forward at `at` on `listeners` until it is dropped.
    pub(super) fn serving(&self, at: At, listeners: Vec<TcpListener>, listening: Arc<Listening>) -> TaskGuard {
        let me = self.me.clone();
        let to = self.forwards.to_machine(at.0);
        TaskGuard::spawn(async move {
            let mut carrying = JoinSet::new();
            loop {
                let room = to.room().await;
                let accepts = listeners.iter().map(|l| Box::pin(l.accept()));
                let (accepted, ..) = select_all(accepts).await;
                while carrying.try_join_next().is_some() {}
                let tcp = match accepted {
                    Ok((tcp, _)) => tcp,
                    Err(e) => {
                        tokio::time::sleep(after_failed_accept(&e)).await;
                        continue;
                    }
                };
                let one = Carrying { me: me.clone(), at, to: to.clone(), listening: listening.clone(), _room: room };
                carrying.spawn(one.carry(tcp));
            }
        })
    }
}

/// One TCP connection a program made to a forward.
struct Carrying {
    me: Weak<Daemon>,
    at: At,
    to: Arc<ToMachine>,
    listening: Arc<Listening>,
    _room: OwnedSemaphorePermit,
}

impl Carrying {
    /// Carry `tcp` to the port on the machine, dialing it if its forward
    /// connection ended: reset at once if it can't be, or the machine
    /// refuses it, so the program is told at once. Whether the port
    /// listens is found as the machine answers, however long the TCP
    /// connection lasts after.
    async fn carry(self, tcp: TcpStream) {
        let Some(connection) = self.connection().await else { return reset(tcp) };
        let stream = match connection.open_forward(self.at.1).await {
            Ok(stream) => stream,
            Err(_) => return reset(tcp),
        };
        let (me, listening) = (self.me.clone(), self.listening.clone());
        let stream = stream.telling_its_answer(move |answer| answered(&me, &listening, answer));
        let _ = carry(tcp, stream).await;
    }

    /// The machine's forward connection, dialed if it must be. Why one
    /// couldn't be is the program's to find out by trying again: each TCP
    /// connection tries once.
    async fn connection(&self) -> Option<Arc<yori_net::quic::Connection>> {
        let daemon = self.me.upgrade()?;
        self.to.connection(|| daemon.dial_forward(self.at.0)).await.ok()
    }
}

/// The machine answered a TCP connection to a forward's port: whether
/// something listens there, where the answer says.
fn answered(me: &Weak<Daemon>, listening: &Listening, answer: Result<(), Refusal>) {
    let now = match answer {
        Ok(()) => true,
        Err(Refusal::NotListening) => false,
        Err(_) => return,
    };
    if let Some(daemon) = me.upgrade() {
        daemon.forwards.found(listening, now);
    }
}

/// How long to wait before accepting again after `e`: no time after a
/// program that gave up before it was taken, which says nothing of the
/// next; [`ACCEPT_BACKOFF`] after anything else (no file descriptor or
/// memory to spare), which would only fail again at once.
fn after_failed_accept(e: &std::io::Error) -> Duration {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
    match e.kind() {
        ConnectionAborted | ConnectionRefused | ConnectionReset => Duration::ZERO,
        _ => ACCEPT_BACKOFF,
    }
}

/// End `tcp` with a reset: its program is told at once.
fn reset(tcp: TcpStream) {
    let _ = tcp.set_zero_linger();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn a_listener_out_of_file_descriptors_waits_before_accepting_again() {
        let emfile = Error::from_raw_os_error(libc::EMFILE);
        assert_eq!(after_failed_accept(&emfile), ACCEPT_BACKOFF);
        assert_eq!(after_failed_accept(&Error::from(ErrorKind::OutOfMemory)), ACCEPT_BACKOFF);
    }

    #[test]
    fn a_program_that_gave_up_before_it_was_taken_doesnt_hold_up_the_next() {
        assert_eq!(after_failed_accept(&Error::from(ErrorKind::ConnectionAborted)), Duration::ZERO);
    }
}
