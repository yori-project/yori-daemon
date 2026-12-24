//! Stop a real fork between persisting its start and dispatching the spawn.

use crate::config::{Config, Launch};
use crate::grant::MadeFrom;
use crate::holder::{self, program::kept_chat};
use crate::link::{Link, Speaks};
use crate::state;
use crate::terminal::{Event, Terminal};
use crate::test_hooks::holds::HoldEnded;
use crate::version;
use crate::worktrees::scratch::Scratch;
use crate::{Conn, Daemon, Grant, Peer, RecordedStarter, Starter};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::task::Poll;
mod commitment;
mod holder_checks;
mod interpreter;
use commitment::CommittedChange;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use yori_net::trust::Added;
use yori_net::{DeviceKey, PublicKey};
use yori_proto::holder::ToHolder;

const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const NEXT: &str = "22222222-2222-4222-8222-222222222222";

enum At {
    Written,
    TrustWait,
}

// Only the child sees the stand-in on PATH. A fresh process also isolates
// the signal disposition set by the holder from other tests in this binary.
macro_rules! race {
    ($name:ident, $change:expr, $reason:literal) => {
        race!($name, At::Written, $change, $reason);
    };
    ($name:ident, $at:expr, $change:expr, $reason:literal) => {
        race!(
            #[tokio::test]
            $name,
            async |scene, mut outbox| { scene.refused(&mut outbox, $at, $change, $reason).await }
        );
    };
    (#[$runtime:meta] $name:ident, $case:expr) => {
        #[$runtime]
        async fn $name() {
            let test = concat!(module_path!(), "::", stringify!($name)).split_once("::").unwrap().1;
            if std::env::var("YORI_FORK_TEST").as_deref() != Ok(test) {
                return run_isolated(test);
            }
            let home = PathBuf::from(std::env::var_os("YORI_HOME").unwrap());
            tokio::time::timeout(Duration::from_secs(30), exercise(&home, $case)).await.expect("fork race timed out");
            std::fs::write(home.join("finished"), []).unwrap();
        }
    };
}

race!(same_foreground_agent_reports_another_chat, async |s| s.report(NEXT).await, "conversation changed");
race!(
    chat_changes_while_dispatch_waits_for_trust,
    At::TrustWait,
    async |s| s.report(NEXT).await,
    "conversation changed"
);
race!(
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    checked_spawn_is_queued_before_caller_revocation,
    async |scene, outbox| scene.revoke_after_check(outbox).await
);
race!(caller_loses_ownership_with_machine_grant, async |s| s.revoke(s.caller), "only a current machine owner");
race!(source_becomes_shared_before_commitment, async |scene| scene.share(), "only private sessions");
race!(
    #[tokio::test]
    same_pid_interpreter_exec_rejects_the_previous_snapshot,
    async |scene, _outbox| scene.interpreter_replaced().await
);
race!(
    source_is_removed_before_commitment,
    async |scene| {
        assert!(scene.daemon.sessions.lock().unwrap().remove(&scene.source));
    },
    "source terminal ended meanwhile"
);
race!(
    #[tokio::test]
    saved_chat_changes_after_enqueue_before_the_actual_holder_spawn,
    async |scene, outbox| scene.refused_by_holder(outbox, holder_checks::Change::Chat).await
);
race!(
    #[tokio::test]
    directory_is_replaced_after_enqueue_before_the_actual_holder_spawn,
    async |scene, outbox| scene.refused_by_holder(outbox, holder_checks::Change::Directory).await
);
race!(
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    inprocess_sharing_after_commitment_does_not_cancel_the_committed_spawn,
    async |scene, outbox| scene.change_after_commit(outbox, CommittedChange::Share).await
);
race!(
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    removal_after_commitment_does_not_cancel_the_committed_spawn,
    async |scene, outbox| scene.change_after_commit(outbox, CommittedChange::Remove).await
);
race!(starter_loses_ownership_while_caller_remains_owner, async |s| s.revoke(s.starter), "not started by");
race!(
    source_reconnects_on_another_open_link,
    async |s| s.source.relink(s.replacement.clone()),
    "source terminal changed"
);
race!(
    source_launch_token_changes,
    async |s| {
        let token = holder::sweep::new_token().unwrap();
        s.source.set_token_hash(Some(holder::sweep::TokenHash::of(&token)));
    },
    "source terminal changed"
);
race!(source_folder_disappears, async |s| std::fs::remove_dir(&s.folder).unwrap(), "folder is unavailable");
race!(
    source_folder_is_recreated_at_the_same_path,
    async |s| {
        std::fs::remove_dir(&s.folder).unwrap();
        std::fs::create_dir(&s.folder).unwrap();
    },
    "folder is unavailable"
);

fn run_isolated(test: &str) {
    let scratch = Scratch::new();
    let home = scratch.path();
    let exe = std::env::current_exe().unwrap();
    std::os::unix::fs::symlink("/bin/bash", home.join("codex")).unwrap();
    std::os::unix::fs::symlink(&exe, home.join("hook")).unwrap();
    let status = crate::platform::command::new(exe)
        .args(["--exact", test, "--nocapture"])
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env("YORI_FORK_TEST", test)
        .env("YORI_HOME", home)
        .env("PATH", home)
        .status()
        .unwrap();
    assert!(status.success() && home.join("finished").exists(), "{test}: {status}");
}

// "codex resume" leaves one foreground process reading hook events. Bash
// reads the file named resume and never evaluates the events as commands.
const STAND_IN: &str = r#"
while IFS= read -r event; do
    if [[ "$event" == replace-interpreter ]]; then
        exec "$YORI_HOME/codex" "$YORI_HOME/replacement"
    fi
    "$YORI_HOME/hook" --exact request::forking::races::session_start_hook --ignored <<< "$event" || exit 1
    echo reported
done
"#;

#[test]
#[ignore = "invoked by the foreground stand-in"]
fn session_start_hook() {
    let home = PathBuf::from(std::env::var_os("YORI_HOME").unwrap());
    holder::remember_chat(&home, std::io::stdin().lock()).unwrap();
}

struct Scene<'a> {
    home: &'a Path,
    folder: PathBuf,
    daemon: Arc<Daemon>,
    source: Arc<Terminal>,
    caller: PublicKey,
    starter: PublicKey,
    replacement: Arc<Link>,
}

async fn exercise(home: &Path, case: impl AsyncFnOnce(&Scene<'_>, mpsc::UnboundedReceiver<ToHolder>)) {
    let (mut target, outbox) = Link::to_outbox(Speaks::One);
    Arc::get_mut(&mut target).unwrap().hello.capabilities.push("checked-spawn".into());
    let build = version::info(target.build());
    let limits = holder::Limiting { cap: crate::platform::limits::PROCESS_CAP, cgroup: Err("in-process test".into()) };
    // The ordinary in-process holder has no home and never writes observations.
    let mut serving = std::pin::pin!(holder::run_process(home, &build.version, &build.build, limits));
    assert!(futures_util::poll!(&mut serving).is_pending(), "holder did not start");
    let run = async {
        let mut config = Config::new(Some(home.to_owned()), None, build.clone(), Launch::InProcess, vec![]);
        config.only_awaited_writes = true;
        let daemon = Daemon::start(config).await.unwrap();
        let (replacement, _other) = Link::to_outbox(Speaks::One);
        let scene = Scene::start(home, daemon, replacement).await;
        let original = scene.source.link();
        let hash = scene.source.token_hash();
        scene.daemon.holders.links.lock().unwrap().insert(0, target.clone());
        case(&scene, outbox).await;
        scene.source.relink(original);
        scene.source.set_token_hash(hash);
        scene.source.kill().unwrap();
        scene.daemon
    };
    let (served, _daemon) = tokio::join!(serving, run);
    served.unwrap();
}

impl<'a> Scene<'a> {
    async fn start(home: &'a Path, daemon: Arc<Daemon>, replacement: Arc<Link>) -> Self {
        let caller = DeviceKey::generate().unwrap().public();
        let starter = DeviceKey::generate().unwrap().public();
        daemon
            .identity
            .change(|trust| {
                trust.add_device(caller, "desk", Added::Pair, 0)?;
                trust.add_device(starter, "laptop", Added::Pair, 0)?;
                Ok(())
            })
            .unwrap();
        let folder = home.join("work");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("resume"), STAND_IN).unwrap();
        let place = daemon.sessions.lock().unwrap().begin_new("source", None).unwrap();
        let (wake, _) = daemon.events.subscribe(2, Grant::Machine, None, None);
        let source = daemon
            .spawn_terminal(
                place,
                (RecordedStarter::Named(Starter::Key(*starter.as_bytes())), None),
                None,
                Some(vec![home.join("codex").to_str().unwrap().into(), "resume".into()]),
                Some(folder.to_str().unwrap().into()),
                80,
                24,
                false,
            )
            .await
            .unwrap();
        // The holder records the active process before announcing its name.
        while kept_chat::saved(home, source.token_hash().unwrap()).is_none() {
            assert!(source.is_running(), "stand-in exited before its observation");
            wake.notified().await;
        }
        let scene = Self { home, folder, daemon, source, caller, starter, replacement };
        scene.report(FIRST).await;
        std::fs::remove_file(scene.folder.join("resume")).unwrap();
        scene
    }

    async fn report(&self, id: &str) {
        let mut events = self.source.subscribe_for_tests();
        let bytes = format!("{{\"session_id\":\"{id}\"}}\n").into_bytes();
        self.source.link().send(ToHolder::Input { id: self.source.holder_id(), bytes });
        let mut output = Vec::new();
        while !String::from_utf8_lossy(&output).contains("reported") {
            match events.recv().await.unwrap() {
                Event::Output(bytes) => output.extend_from_slice(&bytes),
                Event::Exited { .. } | Event::Lost => panic!("hook failed: {}", String::from_utf8_lossy(&output)),
                _ => {}
            }
        }
        assert_eq!(self.live().command, [self.home.join("codex").to_str().unwrap(), "fork", id]);
    }

    fn live(&self) -> kept_chat::Live {
        let hash = self.source.token_hash().unwrap();
        kept_chat::live(self.home, hash, self.source.program_session().unwrap()).unwrap()
    }

    fn revoke(&self, key: PublicKey) {
        self.daemon.identity.change(|trust| trust.untrust(&key, None)).unwrap();
        assert!(self.daemon.identity.trusted(&key).is_none());
    }

    fn share(&self) {
        let member = DeviceKey::generate().unwrap().public();
        self.daemon
            .trust
            .keyed
            .lock()
            .unwrap()
            .insert(*member.as_bytes(), Grant::sessions([(self.source.session(), yori_proto::Role::Viewer)]));
        self.daemon.grants_changed();
        assert!(self.daemon.sessions.lock().unwrap().is_shared(self.source.session()));
    }

    async fn refused(
        &self,
        outbox: &mut mpsc::UnboundedReceiver<ToHolder>,
        at: At,
        change: impl AsyncFn(&Scene<'_>),
        reason: &str,
    ) {
        let conn = owner(self.caller);
        let target = self.daemon.current_holder().await.unwrap();
        let address = yori_proto::id_address(self.source.id());
        let held = Release(self.daemon.pause_before_writing_records());
        let mut fork = std::pin::pin!(self.daemon.fork_conversation(&conn, 1, &address, ((80, 24), true)));
        tokio::select! {
            reply = &mut fork => panic!("fork ended before record_start: {reply:?}"),
            _ = held.0.reached.notified() => {}
        }
        // Keep the request unpolled while the blocking writer finishes.
        // pause_before_recording_start would already be past the spawn.
        drop(held);
        let pending = written_start(self.daemon.clone(), target.hello.instance).await;
        if matches!(at, At::TrustWait) {
            wait_for_trust(&self.daemon, &mut fork).await;
        }
        assert!(outbox.is_empty());
        change(self).await;
        assert!(conn.grant.owns_machine() && conn.hangup.borrow().is_none());
        let error = tokio::select! {
            reply = &mut fork => reply.unwrap_err(),
            sent = outbox.recv() => {
                let Some(ToHolder::SpawnChecked { spawn, .. }) = sent else {
                    panic!("unexpected destination holder activity");
                };
                assert_eq!(spawn.id, pending.1);
                assert_eq!(spawn.argv, [self.home.join("codex").to_str().unwrap(), "fork", FIRST]);
                panic!("the holder was asked to start the original fork after the source changed");
            },
        };
        assert!(error.to_string().contains(reason), "{error:#}");
        assert!(outbox.is_empty());
        assert!(self.daemon.starts_settled().await);
        assert_eq!(self.daemon.ended_tokens_kept(), 0);
        assert!(!self.daemon.records.lock().unwrap().contains_key(&pending));
        assert!(pending_ids(self.home).is_empty());
        let sessions = self.daemon.sessions.lock().unwrap();
        let present = sessions.terminals();
        assert_eq!(sessions.iter().count(), usize::from(!present.is_empty()));
        assert!(sessions.starting().is_empty());
        assert!(present.iter().all(|terminal| Arc::ptr_eq(terminal, &self.source)));
        assert!(self.source.is_running());
    }
}

// Tokio hands a released mutex directly to its first waiter. The fork is
// the only other contender. Once it has the permit, keep it unpolled until
// the hook has changed the conversation.
async fn wait_for_trust(daemon: &Daemon, mut fork: impl Future + Unpin) {
    let changing = &daemon.trust.changing;
    std::future::poll_fn(|cx| {
        let held = changing.try_lock().unwrap();
        assert!(std::pin::Pin::new(&mut fork).poll(cx).is_pending());
        drop(held);
        match changing.try_lock() {
            Ok(_) => Poll::Pending,
            Err(_) => Poll::Ready(()),
        }
    })
    .await;
}

struct Release(Arc<HoldEnded>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.let_go();
    }
}

async fn written_start(daemon: Arc<Daemon>, instance: u64) -> (u64, u64) {
    tokio::task::spawn_blocking(move || {
        let home = daemon.config.home.as_deref().unwrap();
        let _written = daemon.state_files.records.writing.lock().unwrap();
        let state::Loaded::Read { value: (file, _), .. } = state::load_terminals(home).unwrap() else {
            panic!("missing terminal records")
        };
        let start = file.records.iter().find(|r| r.instance == instance).expect("missing fork record");
        assert!(start.program_session.is_none());
        assert_eq!(pending_ids(home), [start.session.as_ref().unwrap().id]);
        (instance, start.terminal)
    })
    .await
    .unwrap()
}

fn pending_ids(home: &Path) -> Vec<u64> {
    let state::Loaded::Read { value, .. } = state::load_sessions(home).unwrap() else { panic!("missing sessions") };
    value.sessions.into_iter().flat_map(|s| s.terminals).filter(|t| t.pending).map(|t| t.id).collect()
}

fn owner(key: PublicKey) -> Conn {
    Conn {
        checked_paste: Arc::default(),
        id: 1,
        changing_keys: Arc::default(),
        name: "desk".into(),
        capabilities: Arc::new([]),
        grant: Grant::Machine,
        peer: Peer::Key { key, network: false },
        out: mpsc::channel(1).0,
        channels: Arc::default(),
        handed_over: Arc::default(),
        subscription: Arc::default(),
        hangup: Arc::new(watch::channel(None).0),
        flushes: Arc::default(),
        looking: Arc::default(),
        caller: MadeFrom::Outside,
    }
}
