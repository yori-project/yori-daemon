use super::HandoverSource;
use crate::config::{Config, Launch};
use crate::grant::MadeFrom;
use crate::holder;
use crate::link::{Link, Speaks};
use crate::terminal::{Event, Terminal};
use crate::worktrees::scratch::Scratch;
use crate::{Conn, Daemon, Grant, Peer, RecordedStarter, Starter};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use yori_net::trust::Added;
use yori_net::{DeviceKey, PublicKey};
use yori_proto::agent_handover::{Command, SourceAddress};

#[tokio::test]
async fn checked_source_authority_identity_folder_and_unrelated_events() {
    if std::env::var_os("YORI_HANDOVER_TEST_CHILD").is_none() {
        let scratch = Scratch::new();
        let status = crate::platform::command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "request::agent_handover::tests::checked_source_authority_identity_folder_and_unrelated_events",
                "--nocapture",
            ])
            .env("YORI_HOME", scratch.path())
            .env("YORI_APP_HOME", scratch.path().join("app"))
            .env("YORI_CONFIG_HOME", scratch.path().join("config"))
            .env("YORI_HANDOVER_TEST_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        assert!(scratch.path().join("finished").exists());
        return;
    }
    let home = PathBuf::from(std::env::var_os("YORI_HOME").unwrap());
    tokio::time::timeout(Duration::from_secs(30), exercise(&home)).await.expect("handover source test timed out");
    std::fs::write(home.join("finished"), []).unwrap();
}

async fn exercise(home: &Path) {
    let (link, _outbox) = Link::to_outbox(Speaks::One);
    let build = crate::version::info(link.build());
    let limits = holder::Limiting { cap: crate::platform::limits::PROCESS_CAP, cgroup: Err("in-process test".into()) };
    let mut serving = std::pin::pin!(holder::run_process(home, &build.version, &build.build, limits));
    assert!(futures_util::poll!(&mut serving).is_pending());
    let run = async {
        let config = Config::new(Some(home.to_owned()), None, build.clone(), Launch::InProcess, vec![]);
        let daemon = Daemon::start(config).await.unwrap();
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
        let source = start_standin(&daemon, &folder, starter, "source").await;
        let conn = owner(caller);
        let scene = Scene { daemon, conn, source, folder, caller, starter };
        scene.check().await;
        scene.source.kill().unwrap();
        scene.daemon
    };
    let (served, _daemon) = tokio::join!(serving, run);
    served.unwrap();
}

struct Scene {
    daemon: Arc<Daemon>,
    conn: Conn,
    source: Arc<Terminal>,
    folder: PathBuf,
    caller: PublicKey,
    starter: PublicKey,
}

impl Scene {
    fn address(&self) -> SourceAddress {
        SourceAddress::new(self.source.session(), self.source.id(), self.folder.to_str().unwrap().into()).unwrap()
    }

    async fn check(&self) {
        let observed = HandoverSource::observe(&self.daemon, &self.conn, self.address()).await.unwrap();
        let descriptor = observed.descriptor().clone();
        let before = self.daemon.events.now();
        let unrelated = start_standin(&self.daemon, &self.folder, self.starter, "other").await;
        let after = self.daemon.events.now();
        assert_eq!(before.0, after.0);
        assert!(after.1 > before.1);
        let mut output = unrelated.subscribe_for_tests();
        unrelated.link().send(yori_proto::holder::ToHolder::Input {
            id: unrelated.holder_id(),
            bytes: b"unrelated output\n".to_vec(),
        });
        while !matches!(output.recv().await.unwrap(), Event::Output(_)) {}
        let command = Command::new("/bin/cat".into(), vec![]).unwrap();
        let reviewed =
            HandoverSource::reviewed(&self.daemon, &self.conn, descriptor.clone(), command.clone()).await.unwrap();
        reviewed.recheck(&self.daemon).await.unwrap();
        unrelated.kill().unwrap();
        self.check_connection_and_folder(&descriptor, command).await;
        self.check_authority(&observed).await;
        let original = self.source.token_hash();
        self.source.set_token_hash(Some(holder::sweep::TokenHash::of("different test launch")));
        assert!(observed.recheck(&self.daemon).await.is_err());
        self.source.set_token_hash(original);
        observed.recheck(&self.daemon).await.unwrap();
        let (replacement, _outbox) = Link::to_outbox(Speaks::One);
        let original = self.source.link();
        self.source.relink(replacement);
        assert!(observed.recheck(&self.daemon).await.is_err());
        self.source.relink(original);
        std::fs::rename(&self.folder, self.folder.with_extension("moved")).unwrap();
        std::fs::create_dir(&self.folder).unwrap();
        assert!(observed.recheck(&self.daemon).await.is_err());
    }

    async fn check_connection_and_folder(&self, descriptor: &yori_proto::agent_handover::Source, command: Command) {
        let mut other = owner(self.caller);
        other.id += 1;
        assert!(HandoverSource::reviewed(&self.daemon, &other, descriptor.clone(), command).await.is_err());
        let wrong =
            SourceAddress::new(self.source.session() + 1, self.source.id(), self.folder.to_str().unwrap().into())
                .unwrap();
        assert!(HandoverSource::observe(&self.daemon, &self.conn, wrong).await.is_err());
        let wrong = SourceAddress::new(self.source.session(), self.source.id(), "/different".into()).unwrap();
        assert!(HandoverSource::observe(&self.daemon, &self.conn, wrong).await.is_err());
    }

    async fn check_authority(&self, observed: &HandoverSource) {
        for key in [self.caller, self.starter] {
            self.daemon.identity.change(|trust| trust.untrust(&key, None)).unwrap();
            assert!(observed.recheck(&self.daemon).await.is_err());
            self.daemon.identity.change(|trust| trust.add_device(key, "owner", Added::Pair, 0).map(|_| ())).unwrap();
            observed.recheck(&self.daemon).await.unwrap();
        }
        let mut member = self.conn.clone();
        member.grant = Grant::sessions([(self.source.session(), yori_proto::Role::Editor)]);
        assert!(HandoverSource::observe(&self.daemon, &member, self.address()).await.is_err());
        self.daemon.sessions.lock().unwrap().set_shared([self.source.session()].into_iter().collect());
        assert!(observed.recheck(&self.daemon).await.is_err());
        self.daemon.sessions.lock().unwrap().set_shared(Default::default());
        observed.recheck(&self.daemon).await.unwrap();
    }
}

async fn start_standin(daemon: &Daemon, folder: &Path, starter: PublicKey, name: &str) -> Arc<Terminal> {
    let place = daemon.sessions.lock().unwrap().begin_new(name, None).unwrap();
    daemon
        .spawn_terminal(
            place,
            (RecordedStarter::Named(Starter::Key(*starter.as_bytes())), None),
            None,
            Some(vec!["/bin/cat".into()]),
            Some(folder.to_str().unwrap().into()),
            80,
            24,
            false,
        )
        .await
        .unwrap()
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
