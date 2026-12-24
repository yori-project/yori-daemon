use super::*;

pub(super) enum Change {
    Chat,
    Directory,
}

impl Scene<'_> {
    pub(super) async fn refused_by_holder(&self, mut outbox: mpsc::UnboundedReceiver<ToHolder>, change: Change) {
        let daemon = self.daemon.clone();
        let conn = owner(self.caller);
        let address = yori_proto::id_address(self.source.id());
        let fork = tokio::spawn(async move { daemon.fork_conversation(&conn, 1, &address, ((80, 24), true)).await });
        let request = outbox.recv().await.expect("checked spawn was not queued");
        assert!(matches!(request, ToHolder::SpawnChecked { .. }));
        match change {
            Change::Chat => self.report(NEXT).await,
            Change::Directory => {
                std::fs::rename(&self.folder, self.home.join("moved")).unwrap();
                std::fs::create_dir(&self.folder).unwrap();
            }
        }
        let holder = self.source.link();
        let id = holder.reserve().unwrap();
        let answer = holder.spawn_as(id, request).unwrap().await.unwrap();
        holder.send(ToHolder::Forget { id });
        assert!(answer.is_err(), "the holder started from changed source facts: {answer:?}");
        fork.abort();
        assert!(fork.await.unwrap_err().is_cancelled());
        assert!(self.source.is_running());
    }
}
