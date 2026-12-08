//! A scratch home with git repositories in it, an in-process daemon whose
//! home that is, and a connection to it. The daemon's own git reads no
//! one's settings: each test runs through [`isolated`].

#[path = "../../src/worktrees/scratch.rs"]
mod scratch;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Config, Daemon, Grant, Launch, Places, version};
use yori_proto::{
    self as proto, AgainstDefault, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Repository, ServerMsg,
    WORKTREES_SINCE, Worktree, WorktreeFacts, WorktreeState,
};

pub const WAIT: Duration = Duration::from_secs(30);

/// When every commit a test makes was made, in seconds since 1970.
pub const COMMITTED: u64 = 1_794_190_000;

/// Run `test` with git, the daemon's too, reading neither this user's nor
/// this system's settings: what it counts must not depend on whose
/// machine runs it.
pub fn isolated(test: impl Future<Output = ()>) {
    // SAFETY: set before this test's runtime starts anything that reads
    // the environment; each test is a process of its own under nextest,
    // and every test sets the same values.
    unsafe {
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    }
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(test);
}

/// A scratch folder, removed on drop: `home` in it is the user's home the
/// daemon searches, `yori` the daemon's own.
pub struct Scratch(scratch::Scratch);

impl Scratch {
    pub fn new() -> Scratch {
        let scratch = Scratch(scratch::Scratch::new());
        scratch.0.folder("home");
        scratch
    }

    /// A program in it that runs `script` with `/bin/sh`.
    pub fn program(&self, name: &str, script: &str) -> PathBuf {
        self.0.program(name, script)
    }

    pub fn home(&self) -> PathBuf {
        self.0.path().join("home")
    }

    /// The path of `name` in the home, as the daemon tells it.
    pub fn at(&self, name: &str) -> String {
        self.home().join(name).display().to_string()
    }

    /// Run `git <args>` in the home's folder `name`, with no one's own
    /// git settings and every commit made at [`COMMITTED`]: its output.
    pub fn git(&self, name: &str, args: &[&str]) -> String {
        let folder = self.0.folder(&format!("home/{name}"));
        let ran = Command::new("git")
            .current_dir(&folder)
            .args(["-c", "init.defaultBranch=main", "-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_DATE", format!("{COMMITTED} +0000"))
            .env("GIT_COMMITTER_DATE", format!("{COMMITTED} +0000"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "git {args:?} in {name}: {said}");
        String::from_utf8_lossy(&ran.stdout).trim().to_string()
    }

    /// Write `text` to `file` in the home.
    pub fn write(&self, file: &str, text: &str) {
        self.0.file(&format!("home/{file}"), text);
    }

    /// A repository `name` in the home with one commit on `main`.
    pub fn repository(&self, name: &str) {
        self.git(name, &["init", "-q"]);
        self.write(&format!("{name}/README.md"), "one\n");
        self.commit(name, "first");
    }

    /// Commit everything in the home's folder `name`.
    pub fn commit(&self, name: &str, message: &str) {
        self.git(name, &["add", "-A"]);
        self.git(name, &["commit", "-q", "-m", message]);
    }

    /// A linked worktree of `repository` at `name` in the home, on a new
    /// branch `branch`.
    pub fn worktree(&self, repository: &str, name: &str, branch: &str) {
        self.git(repository, &["worktree", "add", "-q", "-b", branch, &self.at(name)]);
    }
}

/// An in-process daemon whose user's home is the scratch's `home`, and
/// whose own home is its `yori`.
pub async fn daemon(scratch: &Scratch) -> Arc<Daemon> {
    let (home, put) = (scratch.0.folder("yori"), scratch.0.folder("tmp"));
    // Private, as a put base must be.
    std::fs::set_permissions(&put, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut config = Config::new(Some(home), None, version::info("test"), Launch::InProcess);
    config.places = Places { home: scratch.home(), put };
    Daemon::start(config).await.unwrap()
}

/// One connection.
pub struct Conn {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
    /// The version it said hello in: what it is sent is in that shape.
    version: u32,
}

impl Conn {
    pub async fn connect(daemon: &Arc<Daemon>, grant: Grant) -> Conn {
        Conn::connect_speaking(daemon, grant, PROTOCOL_VERSION).await
    }

    /// A connection of the version before the sizes (34), released in
    /// v0.4.20: it is listed every repository and every checkout, once,
    /// as that version always was.
    pub async fn before_sizes(daemon: &Arc<Daemon>, grant: Grant) -> Conn {
        Conn::connect_speaking(daemon, grant, WORKTREES_SINCE).await
    }

    /// A connection that said hello in `version`.
    pub async fn connect_speaking(daemon: &Arc<Daemon>, grant: Grant, version: u32) -> Conn {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c = Conn { rd: proto::reader(r), wr: proto::writer(w), next: 0, version };
        proto::send_hello(&mut c.wr, &Hello { version, name: "t".into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => assert!(w.capabilities.iter().any(|c| c == "worktrees")),
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    /// Send the request `ask` makes and wait for its answer, passing over
    /// everything else.
    pub async fn ask(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        let id = self.send(ask).await;
        self.heard_until_answer(id).await.pop().expect("the answer")
    }

    /// Send the request `ask` makes, waiting for nothing: its id.
    pub async fn send(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> u64 {
        self.next += 1;
        proto::send_client_on(&mut self.wr, 0, &ask(self.next), self.version).await.unwrap();
        self.next
    }

    /// Everything sent from now up to and including the answer to
    /// request `id`, in order.
    pub async fn heard_until_answer(&mut self, id: u64) -> Vec<ServerMsg> {
        let mut heard = Vec::new();
        loop {
            let msg = self.heard().await;
            let answers = msg.id() == Some(id);
            heard.push(msg);
            if answers {
                return heard;
            }
        }
    }

    /// The next message sent, read in the shape of this connection's
    /// version.
    pub async fn heard(&mut self) -> ServerMsg {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.expect("timed out").unwrap().unwrap();
        proto::decode_server_on(&frame, self.version).unwrap().1
    }

    /// Ask for the worktrees: what the daemon lists.
    pub async fn worktrees(&mut self) -> Listed {
        Listed::from(self.ask(|id| ClientMsg::Worktrees { id }).await)
    }

    /// Ask to remove the worktree at `path`: the answer.
    pub async fn remove(&mut self, path: &str, force: bool, delete_branch: bool) -> ServerMsg {
        self.ask(|id| ClientMsg::RemoveWorktree { id, path: path.into(), force, delete_branch }).await
    }

    /// Start a terminal in `folder`: its id.
    pub async fn terminal_in(&mut self, folder: &Path) -> u64 {
        let cwd = Some(folder.display().to_string());
        let create = |id| ClientMsg::Create {
            id,
            name: None,
            command: Some(vec!["cat".into()]),
            cwd,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        };
        let ServerMsg::Created { .. } = self.ask(create).await else { panic!("not created") };
        let ServerMsg::Snapshot { sessions, .. } =
            self.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await
        else {
            panic!("no snapshot")
        };
        let folder = folder.display().to_string();
        let started = sessions.iter().flat_map(|s| &s.terminals).find(|t| t.folder.as_deref() == Some(&folder));
        started.expect("the terminal just started is listed in its folder").id
    }
}

/// A `WorktreeList`.
#[derive(Debug)]
pub struct Listed {
    pub id: u64,
    pub searched_at: u64,
    pub cut: bool,
    pub now: u64,
    pub generation: u64,
    pub repositories: Vec<Repository>,
}

impl From<ServerMsg> for Listed {
    fn from(msg: ServerMsg) -> Listed {
        match msg {
            ServerMsg::WorktreeList { id, searched_at, cut, now, generation, repositories } => {
                Listed { id, searched_at, cut, now, generation, repositories }
            }
            other => panic!("expected the worktrees, got {other:?}"),
        }
    }
}

impl Listed {
    /// The repository whose main checkout is at `path`.
    pub fn repository(&self, path: &str) -> &Repository {
        let found = self.repositories.iter().find(|r| r.path == path);
        found.unwrap_or_else(|| panic!("{path} isn't listed: {:?}", self.paths()))
    }

    /// The worktree at `path`, if any repository lists it.
    pub fn worktree(&self, path: &str) -> Option<&Worktree> {
        self.repositories.iter().flat_map(|r| &r.worktrees).find(|w| w.path == path)
    }

    /// Every repository's main checkout.
    pub fn paths(&self) -> Vec<&str> {
        self.repositories.iter().map(|r| r.path.as_str()).collect()
    }
}

/// What git read of `worktree`: it must have been readable.
pub fn facts(worktree: &Worktree) -> &WorktreeFacts {
    match &worktree.state {
        WorktreeState::Read(facts) => facts,
        WorktreeState::Unreadable { reason } => panic!("{} wasn't read: {reason}", worktree.path),
    }
}

/// What `worktree` was counted against its default branch as, if it was
/// compared with one.
pub fn counts_of(worktree: &Worktree) -> Option<AgainstDefault> {
    facts(worktree).compared_with.counts()
}

/// A refusal's words.
pub fn refused(msg: &ServerMsg) -> &str {
    match msg {
        ServerMsg::Error { id: Some(_), message } => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}
