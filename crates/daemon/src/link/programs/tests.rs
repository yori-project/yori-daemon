use super::*;
use crate::holder::checked_folder::CheckedFolder;
use crate::link::Speaks;
use crate::worktrees::scratch::Scratch;
use yori_proto::holder::FromHolder;

#[tokio::test]
async fn cancelling_a_spawn_waiter_keeps_the_directory_pinned_until_the_holder_answers() {
    let scratch = Scratch::new();
    let folder = CheckedFolder::capture(scratch.path()).unwrap();
    let pin = folder.pin();
    let weak = Arc::downgrade(&pin);
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    let id = link.reserve().unwrap();
    let request = ToHolder::Spawn {
        id,
        name: "work/1".into(),
        command: "shell".into(),
        argv: None,
        cwd: None,
        env: vec![],
        cols: 80,
        rows: 24,
    };
    let answer = link.spawn_pinned(id, request, Some(pin)).unwrap();
    drop(folder);
    drop(answer);
    assert!(weak.upgrade().is_some());
    assert!(matches!(outbox.recv().await, Some(ToHolder::Spawn { .. })));
    link.dispatch(&crate::Daemon::new(), FromHolder::SpawnFailed { id, reason: "cancelled".into() });
    assert!(weak.upgrade().is_none());
}
