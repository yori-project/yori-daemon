use super::*;
use std::sync::Mutex;
use std::task::{Context, Wake, Waker};

pub(super) enum CommittedChange {
    Share,
    Remove,
}

impl Scene<'_> {
    pub(super) async fn change_after_commit(
        &self,
        mut outbox: mpsc::UnboundedReceiver<ToHolder>,
        change: CommittedChange,
    ) {
        let original = self.live();
        let daemon = self.daemon.clone();
        let conn = owner(self.caller);
        let address = yori_proto::id_address(self.source.id());
        let held = Release(daemon.pause_before_checked_spawn());
        let mut fork =
            tokio::spawn(async move { daemon.fork_conversation(&conn, 1, &address, ((80, 24), true)).await });
        tokio::select! {
            reply = &mut fork => panic!("fork ended before commitment: {reply:?}"),
            _ = held.0.reached.notified() => {}
        }
        assert!(self.daemon.trust.changing.try_lock().is_err());
        assert!(outbox.is_empty());
        match change {
            CommittedChange::Share => self.share(),
            CommittedChange::Remove => assert!(self.daemon.sessions.lock().unwrap().remove(&self.source)),
        }
        drop(held);
        let Some(ToHolder::SpawnChecked { spawn, .. }) = outbox.recv().await else { panic!("no committed spawn") };
        assert_eq!(spawn.argv, original.command);
        fork.abort();
        assert!(fork.await.unwrap_err().is_cancelled());
        assert!(self.source.is_running());
        assert!(self.live() == original);
    }

    pub(super) async fn revoke_after_check(&self, outbox: mpsc::UnboundedReceiver<ToHolder>) {
        let original = self.live();
        let target = self.daemon.current_holder().await.unwrap();
        let daemon = self.daemon.clone();
        let conn = owner(self.caller);
        let address = yori_proto::id_address(self.source.id());
        let held = Release(daemon.pause_before_checked_spawn());
        let mut fork =
            tokio::spawn(async move { daemon.fork_conversation(&conn, 1, &address, ((80, 24), true)).await });
        tokio::select! {
            reply = &mut fork => panic!("fork ended before checked spawn: {reply:?}"),
            _ = held.0.reached.notified() => {}
        }
        assert!(self.daemon.trust.changing.try_lock().is_err(), "trust unlocked before enqueue");
        let pending = written_start(self.daemon.clone(), target.hello.instance).await;
        assert!(outbox.is_empty());

        let revoker = Conn { id: 2, name: "laptop".into(), ..owner(self.starter) };
        let caller = self.caller.to_string();
        let revoke = self.daemon.untrust(&revoker, &caller, None, false);
        let mut revoke = std::pin::pin!(tokio::task::unconstrained(revoke));
        let (observed, mut at_unlock) = mpsc::unbounded_channel();
        let waker = Waker::from(Arc::new(TrustWaiter { outbox: Mutex::new(outbox), observed }));
        assert!(revoke.as_mut().poll(&mut Context::from_waker(&waker)).is_pending());
        assert!(!self.daemon.trust.changing_keys.lock().unwrap().contains(self.caller.as_bytes()));
        assert!(self.daemon.identity.trusted(&self.caller).unwrap().owner);
        drop(held);

        let Some(Ok(ToHolder::SpawnChecked { spawn, .. })) = at_unlock.recv().await else {
            panic!("revocation woke before the checked spawn was queued");
        };
        assert_eq!(spawn.id, pending.1);
        assert_eq!(spawn.argv, original.command);
        assert_eq!(revoke.await.unwrap().key, *self.caller.as_bytes());
        assert!(self.daemon.identity.trusted(&self.caller).is_none());
        fork.abort();
        assert!(fork.await.unwrap_err().is_cancelled());
        let source = self.daemon.terminal_by_id(self.source.id()).unwrap();
        assert!(Arc::ptr_eq(&source, &self.source) && source.is_running());
        assert!(self.live() == original, "the source conversation changed");
    }
}

struct TrustWaiter {
    outbox: Mutex<mpsc::UnboundedReceiver<ToHolder>>,
    observed: mpsc::UnboundedSender<Result<ToHolder, mpsc::error::TryRecvError>>,
}

impl Wake for TrustWaiter {
    fn wake(self: Arc<Self>) {
        let _ = self.observed.send(self.outbox.lock().unwrap().try_recv());
    }
}
