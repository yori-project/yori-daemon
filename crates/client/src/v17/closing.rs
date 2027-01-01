//! How a connection ended, and closing this client for good.

use super::Core;
use super::link::Link;
use crate::Error;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use yori_proto as proto;

impl Core {
    /// `link` has ended: if it was the connection, there is none now, and
    /// what only it said (its build, the files not read) goes with it.
    pub(super) fn lost(&self, link: &Arc<Link>) {
        let was = self.link.send_if_modified(|now| {
            let it = now.as_ref().is_some_and(|l| Arc::ptr_eq(l, link));
            if it {
                *now = None;
            }
            it
        });
        if was {
            self.on_link_lost_hosts();
            self.forget_what_it_said();
            self.connection_lost();
        }
        if was && !self.closed.load(Ordering::Acquire) {
            *self.why.lock().unwrap() = Error::Disconnected;
            *self.ended.lock().unwrap() = Some((link.clone(), tokio::time::Instant::now()));
        }
    }

    /// Why another machine's connection ended before this client was let
    /// in, as its close said (within `close_reason_wait`): a key it doesn't
    /// trust stops the client for good ([`Error::NotTrusted`]); one turned
    /// away for now (it has as many connections as it takes) is tried
    /// again with the growing wait ([`Error::NoDaemon`]), as is any other
    /// end.
    pub(super) async fn why_closed(&self, quic: Option<&yori_net::quic::Connection>) -> Error {
        match self.how_closed(quic).await {
            Some(yori_net::quic::Ended::Refused(why)) => Error::NotTrusted(why),
            Some(yori_net::quic::Ended::Busy(why)) => Error::NoDaemon(why),
            _ => Error::Disconnected,
        }
    }

    /// How another machine's connection ended, as its close said (within
    /// [`proto::timers::Table::close_reason_wait`]); none for this
    /// machine's own socket, or if it hasn't said.
    pub(super) async fn how_closed(&self, quic: Option<&yori_net::quic::Connection>) -> Option<yori_net::quic::Ended> {
        #[cfg(feature = "test-hooks")]
        if self.for_tests.loses_close_reasons.load(Ordering::Relaxed) {
            return None;
        }
        tokio::time::timeout(proto::timers::get().close_reason_wait, quic?.closed()).await.ok()
    }

    /// What closes its connection now, if it is another machine's: the
    /// client going tells that machine at once, never leaving it to its
    /// idle timeout.
    pub fn closer(&self) -> Option<yori_net::quic::Closer> {
        let now = self.link.borrow().as_ref().and_then(|l| l._quic.as_ref().map(|q| q.closer()));
        now.or_else(|| self.closing.lock().unwrap().clone())
    }

    /// Close this client for good, now (its machine is
    /// forgotten): it is never reached again, its connection ends (every
    /// request waiting on it, and every one after, answered `Closed`), and
    /// what closes it there is returned, for the caller to send; what only
    /// the connection said (its build, the files not read) goes with it. The task
    /// that reaches it again is the caller's to stop.
    pub fn close_now(&self) -> Option<yori_net::quic::Closer> {
        self.closed.store(true, Ordering::Release);
        *self.why.lock().unwrap() = Error::Closed;
        let closer = self.closer();
        *self.closing.lock().unwrap() = closer.clone();
        if let Some(link) = self.link.borrow().clone() {
            link.end();
        }
        // Its reader then finds no connection to take down: what only it
        // said goes here.
        self.link.send_replace(None);
        let _ = self.actions.send(None);
        self.news.sandbox.close();
        self.close_hosts();
        self.forget_what_it_said();
        self.connection_lost();
        closer
    }

    /// `Disconnected` is `Closed` once this client is closed for good.
    pub(super) fn after_close(&self, e: Error) -> Error {
        match e {
            Error::Disconnected if self.closed.load(Ordering::Acquire) => Error::Closed,
            e => e,
        }
    }
}
