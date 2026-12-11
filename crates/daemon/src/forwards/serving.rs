//! A forward's listeners served: each TCP connection a program makes to
//! one is carried to the forward's port on its machine, over the
//! machine's forward connection, on a task the forward owns, so stopping
//! the forward ends them all.

use super::held::{At, Listening};
use super::to_machine::ToMachine;
use crate::{Daemon, TaskGuard};
use futures_util::future::select_all;
use std::sync::{Arc, Weak};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::OwnedSemaphorePermit;
use tokio::task::JoinSet;
use yori_net::quic::forward::{NotOpened, Refusal, carry};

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
                // A program that gave up before it was taken: the next.
                let Ok((tcp, _)) = accepted else { continue };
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
    /// refuses it, so the program is told at once.
    async fn carry(self, tcp: TcpStream) {
        let Some(connection) = self.connection().await else { return reset(tcp) };
        let stream = match connection.open_forward(self.at.1).await {
            Ok(stream) => stream,
            Err(_) => return reset(tcp),
        };
        let listening = match carry(tcp, stream).await {
            Ok(_) => true,
            Err(NotOpened::Refused(Refusal::NotListening)) => false,
            Err(_) => return,
        };
        if let Some(daemon) = self.me.upgrade() {
            daemon.forwards.found(&self.listening, listening);
        }
    }

    /// The machine's forward connection, dialed if it must be. Why one
    /// couldn't be is the program's to find out by trying again: each TCP
    /// connection tries once.
    async fn connection(&self) -> Option<Arc<yori_net::quic::Connection>> {
        let daemon = self.me.upgrade()?;
        self.to.connection(|| daemon.dial_forward(self.at.0)).await.ok()
    }
}

/// End `tcp` with a reset: its program is told at once.
fn reset(tcp: TcpStream) {
    let _ = tcp.set_zero_linger();
}
