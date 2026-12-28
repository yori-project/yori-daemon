//! Exec, files and put: only the machine's Owner runs
//! commands and reads and writes files; an Owner or a terminal's driver
//! puts a file next to it; every refusal is an `Error` with the request's
//! id that changes nothing and names nothing the grant doesn't show. An
//! exec's output flows only within its channel's credit, an upload's bytes
//! only within what the daemon granted back, and closing an exec's channel
//! ends it with everything it started. Every file is in a scratch folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::holder::sweep;
use yori_daemon::{Config, Daemon, Grant, Launch, Places, version};
use yori_proto::{
    self as proto, CHANNEL_CREDIT, ClientMsg, ExecEnd, Greeting, Hello, MAX_EXEC_OUTPUT, PROTOCOL_VERSION, Role,
    ServerMsg, Stream,
};

use crate::support;
use support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

/// A scratch folder, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        Scratch(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An in-process daemon whose relative paths and puts are in `scratch`.
async fn daemon(scratch: &Path) -> Arc<Daemon> {
    let mut config = Config::new(None, None, version::info("test"), Launch::InProcess, Vec::new());
    std::fs::create_dir_all(scratch.join("tmp")).unwrap();
    // Private, as a put base must be (one others may write to is refused).
    std::fs::set_permissions(scratch.join("tmp"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    config.places = Places { home: scratch.to_path_buf(), put: scratch.join("tmp") };
    Daemon::start(config).await.unwrap()
}

/// One connection. It grants nothing back by itself: each test says when.
struct Conn {
    id: u64,
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
}

impl Conn {
    async fn connect(daemon: &Arc<Daemon>, grant: Grant) -> Conn {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c = Conn { id: 0, rd: proto::reader(r), wr: proto::writer(w), next: 0 };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: "t".into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => c.id = w.client_id,
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    async fn send(&mut self, channel: u16, msg: ClientMsg) {
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    async fn recv(&mut self) -> (u16, ServerMsg) {
        timeout(WAIT, proto::recv_on(&mut self.rd)).await.expect("timed out").unwrap().expect("the daemon hung up")
    }

    /// The next message within `d`, if one comes.
    async fn recv_within(&mut self, d: Duration) -> Option<(u16, ServerMsg)> {
        timeout(d, proto::recv_on(&mut self.rd)).await.ok().map(|m| m.unwrap().expect("the daemon hung up"))
    }

    /// Send the request `ask` makes and wait for its answer (on any
    /// channel), passing over everything else.
    async fn ask(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> (u16, ServerMsg) {
        self.next += 1;
        let id = self.next;
        self.send(0, ask(id)).await;
        loop {
            let (channel, msg) = self.recv().await;
            if msg.id() == Some(id) {
                return (channel, msg);
            }
        }
    }

    /// As [`Conn::ask`], for a request on a terminal's `channel`.
    async fn ask_on(&mut self, channel: u16, ask: impl FnOnce(u64) -> ClientMsg) -> (u16, ServerMsg) {
        self.next += 1;
        let id = self.next;
        self.send(channel, ask(id)).await;
        loop {
            let (c, msg) = self.recv().await;
            if msg.id() == Some(id) {
                return (c, msg);
            }
        }
    }

    /// Run `argv` (in a clean environment) and follow it to its end,
    /// granting its credit back: stdout, stderr and how it ended.
    async fn run(&mut self, home: &Path, argv: &[&str]) -> (Vec<u8>, Vec<u8>, ExecEnd) {
        let (channel, msg) = self.ask(|id| exec(id, home, argv)).await;
        assert!(matches!(msg, ServerMsg::ExecStarted { .. }), "{msg:?}");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        loop {
            let (c, msg) = self.recv().await;
            if c != channel {
                continue;
            }
            self.grant(channel, &msg).await;
            match msg {
                ServerMsg::ExecOutput { stream: Stream::Stdout, bytes } => out.extend_from_slice(&bytes),
                ServerMsg::ExecOutput { stream: Stream::Stderr, bytes } => err.extend_from_slice(&bytes),
                ServerMsg::ExecEnded(end) => return (out, err, end),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    async fn grant(&mut self, channel: u16, msg: &ServerMsg) {
        let n = msg.credited();
        if n > 0 {
            self.send(channel, ClientMsg::Credit { bytes: u32::try_from(n).unwrap() }).await;
        }
    }
}

fn exec(id: u64, home: &Path, argv: &[&str]) -> ClientMsg {
    let env = vec![
        ("HOME".into(), home.display().to_string()),
        ("SHELL".into(), "/bin/sh".into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
    ];
    ClientMsg::Exec {
        id,
        argv: argv.iter().map(|a| a.to_string()).collect(),
        cwd: None,
        env,
        stdin: None,
        timeout: None,
    }
}

/// A session named `name` (after its folder in `scratch`), its one terminal running `cat`.
async fn session(owner: &mut Conn, scratch: &Path, name: &str) -> (u64, String) {
    let folder = scratch.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: Some(folder.display().to_string()),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let ServerMsg::Created { terminal, .. } = owner.ask(create).await.1 else { panic!("not created") };
    let sessions = match owner.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await.1 {
        ServerMsg::Snapshot { sessions, .. } => sessions,
        other => panic!("{other:?}"),
    };
    let s = sessions.iter().find(|s| s.name == name).unwrap();
    (s.terminals[0].id, terminal)
}

fn refused(msg: &ServerMsg) -> String {
    match msg {
        ServerMsg::Error { id: Some(_), message } => message.clone(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn only_the_machines_owner_runs_commands_and_reads_and_writes_files_and_a_refusal_names_nothing() {
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    let (_, _) = session(&mut owner, &scratch.0, "secret").await;
    let secret = d.session_id("secret").unwrap();
    let file = scratch.0.join("notes.md");
    std::fs::write(&file, b"kept\n").unwrap();
    let path = file.display().to_string();
    // A viewer, an editor and even an Owner of that one session: none owns the machine.
    for role in [Role::Viewer, Role::Editor, Role::Owner] {
        let mut c = Conn::connect(&d, Grant::sessions([(secret, role)])).await;
        let asks: Vec<Box<dyn FnOnce(u64) -> ClientMsg>> = vec![
            Box::new(|id| exec(id, &scratch.0, &["sh", "-c", "echo pwned > pwned"])),
            Box::new(|id| ClientMsg::ReadFile { id, path: path.clone() }),
            Box::new(|id| ClientMsg::WriteFile { id, path: path.clone(), size: 1, unchanged: None }),
            Box::new(|id| ClientMsg::EditFile {
                id,
                path: path.clone(),
                edits: vec![yori_proto::Replace { old: "kept".into(), new: "lost".into() }],
                unchanged: None,
            }),
            Box::new(|id| ClientMsg::ListFolder { id, path: scratch.0.display().to_string() }),
        ];
        for ask in asks {
            let (channel, answer) = c.ask(ask).await;
            assert_eq!(channel, 0, "refused on channel 0, with nothing opened");
            let why = refused(&answer);
            assert!(why.starts_with("only an owner of this machine can "), "{role:?}: {why}");
            for leak in ["secret", "notes.md", &format!("{secret:016x}"), &scratch.0.display().to_string()] {
                assert!(!why.contains(leak), "{role:?}'s refusal names {leak:?}: {why}");
            }
        }
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"kept\n", "nothing changed");
    assert!(!scratch.0.join("pwned").exists(), "nothing ran");
    // The machine's owner may.
    let (out, _, end) = owner.run(&scratch.0, &["sh", "-c", "cat notes.md; exit 4"]).await;
    assert_eq!((out.as_slice(), end.code), (b"kept\n".as_slice(), Some(4)));
}

#[tokio::test]
async fn put_is_for_an_owner_or_the_driver_and_a_terminal_outside_the_grant_is_as_if_it_didnt_exist() {
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    let (pair_id, pair) = session(&mut owner, &scratch.0, "pair").await;
    let (hidden_id, _) = session(&mut owner, &scratch.0, "hidden").await;
    let pair_session = d.session_id("pair").unwrap();
    let put = |terminal: &str| {
        let terminal = terminal.to_string();
        move |id| ClientMsg::Put { id, terminal, name: "a.txt".into(), size: 2 }
    };
    let mut kai = Conn::connect(&d, Grant::sessions([(pair_session, Role::Editor)])).await;
    // Outside his grant, a terminal is refused exactly as one that doesn't exist.
    let hidden = refused(&kai.ask(put("hidden/1")).await.1);
    let missing = refused(&kai.ask(put("nothere/1")).await.1);
    assert_eq!(hidden.replace("hidden", "nothere"), missing);
    let by_id = refused(&kai.ask(put(&proto::id_address(hidden_id))).await.1);
    let no_id = refused(&kai.ask(put(&proto::id_address(hidden_id ^ 1))).await.1);
    assert_eq!(by_id.replace(&format!("{hidden_id:016x}"), &format!("{:016x}", hidden_id ^ 1)), no_id);
    // In it, but not driving: refused, and nothing is made.
    let why = refused(&kai.ask(put(&pair)).await.1);
    assert!(why.contains("only an owner or the driver"), "{why}");
    let folder = scratch.0.join(format!("tmp/yori-{}/put/{pair_id:016x}", unsafe { libc::geteuid() }));
    assert!(!folder.join("a.txt").exists());
    // A viewer never may.
    let mut vera = Conn::connect(&d, Grant::sessions([(pair_session, Role::Viewer)])).await;
    assert!(refused(&vera.ask(put(&pair)).await.1).contains("only an owner or the driver"));
    // Attached first, Kai drives it, and may.
    let (_, attached) = kai.ask(|id| ClientMsg::Attach { id, terminal: pair.clone(), cols: 80, rows: 24 }).await;
    assert!(matches!(attached, ServerMsg::Attached { .. }), "{attached:?}");
    let path = upload(&mut kai, put(&pair), b"hi").await.expect("the driver may put");
    assert_eq!(Path::new(&path), folder.join("a.txt"));
    assert_eq!(std::fs::read(&path).unwrap(), b"hi");
    // An owner may too; the first file is kept.
    let second = upload(&mut owner, put(&pair), b"yo").await.unwrap();
    assert_eq!(Path::new(&second), folder.join("a-2.txt"));
    // Once it has ended it stays listed, exited, and keeps
    // its folder, but takes no more files, from an owner either.
    owner.ask(|id| ClientMsg::Kill { id, terminal: pair.clone() }).await;
    while !matches!(kai.recv().await, (_, ServerMsg::Exited { .. })) {}
    let why = upload(&mut owner, put(&pair), b"no").await.expect_err("an exited terminal takes no files");
    assert!(why.contains("has ended: files are put only to a running terminal"), "{why}");
    let mut left: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name()).collect();
    left.sort();
    assert_eq!(left, ["a-2.txt", "a.txt"], "an exited terminal keeps its folder, and nothing was added");
    // The folder goes with the terminal, once it is removed.
    let (_, removed) = owner.ask(|id| ClientMsg::Remove { id, terminal: pair.clone() }).await;
    assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
    eventually(WAIT, async || holds(!folder.exists()))
        .await
        .unwrap_or_else(|()| panic!("{} is still there after its terminal was removed", folder.display()));
}

/// Send the upload `ask` makes and its bytes within the credit; the path
/// written, or why it failed.
async fn upload(c: &mut Conn, ask: impl FnOnce(u64) -> ClientMsg, bytes: &[u8]) -> Result<String, String> {
    let (channel, ready) = c.ask(ask).await;
    if let ServerMsg::Error { message, .. } = ready {
        return Err(message);
    }
    c.send(channel, ClientMsg::Data(bytes.to_vec().into())).await;
    loop {
        match c.recv().await {
            (ch, ServerMsg::Written { file }) if ch == channel => return Ok(file.path),
            (ch, ServerMsg::Failed { message, .. }) if ch == channel => return Err(message),
            _ => {}
        }
    }
}

#[tokio::test]
async fn an_execs_output_flows_only_within_its_channels_credit() {
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    let (channel, _) = owner.ask(|id| exec(id, &scratch.0, &["head", "-c", "3000000", "/dev/zero"])).await;
    // Granting nothing: most of the channel's credit comes, then, a while
    // after, nothing more than the credit.
    let mut taken = 0usize;
    let mut out = 0usize;
    let deadline = Instant::now() + WAIT;
    loop {
        let wait = if taken > CHANNEL_CREDIT as usize / 2 {
            Duration::from_millis(500)
        } else {
            deadline.saturating_duration_since(Instant::now())
        };
        let Some((c, msg)) = owner.recv_within(wait).await else { break };
        assert_eq!(c, channel);
        taken += msg.credited();
        if let ServerMsg::ExecOutput { bytes, .. } = &msg {
            out += bytes.len();
        }
        assert!(!matches!(msg, ServerMsg::ExecEnded(_)), "it can't have ended: its output isn't all sent");
    }
    assert!(taken <= CHANNEL_CREDIT as usize, "{taken} bytes of credit taken, more than the {CHANNEL_CREDIT} given");
    assert!(taken > CHANNEL_CREDIT as usize / 2, "only {taken} came");
    // Granted back: the rest, up to the bound, then its end.
    owner.send(channel, ClientMsg::Credit { bytes: u32::try_from(taken).unwrap() }).await;
    let end = loop {
        let (c, msg) = owner.recv().await;
        assert_eq!(c, channel);
        owner.grant(channel, &msg).await;
        match msg {
            ServerMsg::ExecOutput { bytes, .. } => out += bytes.len(),
            ServerMsg::ExecEnded(end) => break end,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(out, MAX_EXEC_OUTPUT, "exactly the bound");
    assert!(end.stdout_cut && !end.stderr_cut && end.code == Some(0), "{end:?}");
}

#[tokio::test]
async fn closing_an_execs_channel_ends_it_with_everything_it_started() {
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    // It says its pid and its background job's only once it has started
    // that job: said before, a shell slow to fork (a busy machine) would
    // be looked at with its job not there yet.
    let argv = ["sh", "-c", "sleep 300 & echo $$ $!; exec sleep 300"];
    let (channel, _) = owner.ask(|id| exec(id, &scratch.0, &argv)).await;
    let (mut said, mut errors) = (String::new(), String::new());
    while !said.ends_with('\n') {
        match owner.recv().await.1 {
            ServerMsg::ExecOutput { stream: Stream::Stdout, bytes } => said.push_str(&String::from_utf8_lossy(&bytes)),
            ServerMsg::ExecOutput { stream: Stream::Stderr, bytes } => {
                errors.push_str(&String::from_utf8_lossy(&bytes))
            }
            ServerMsg::ExecEnded(end) => panic!("it ended at once ({end:?}), saying {said:?}, {errors:?}"),
            _ => {}
        }
    }
    let pids: Vec<u32> = said.split_whitespace().filter_map(|p| p.parse().ok()).collect();
    let [pid, job] = pids[..] else { panic!("expected its pid and its job's, got {said:?} ({errors:?})") };
    let session = sweep::Session::of_program(pid);
    let running = sweep::marked(None, Some(session), &[]);
    assert!(running.contains(&pid) && running.contains(&job), "it and its background sleep run: {running:?}");
    owner.send(channel, ClientMsg::Close).await;
    loop {
        let (c, msg) = owner.recv().await;
        if c == channel {
            assert_eq!(msg, ServerMsg::Closed, "nothing more after a cancelled exec");
            break;
        }
    }
    eventually(WAIT, async || holds(sweep::marked(None, Some(session), &[]).is_empty()))
        .await
        .expect("still running after its channel closed");
}

#[tokio::test]
async fn an_upload_past_its_size_or_its_credit_fails_and_leaves_nothing_behind() {
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    let folder = scratch.0.join("out");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("a.bin").display().to_string();
    // More bytes than it said.
    let p = path.clone();
    let why = upload(&mut owner, |id| ClientMsg::WriteFile { id, path: p, size: 10, unchanged: None }, &[7; 11]).await;
    assert!(why.unwrap_err().contains("more than the 10 bytes"));
    // More than its credit, sent without waiting for any back.
    let p = path.clone();
    let size = 3 << 20;
    let (channel, _) = owner.ask(|id| ClientMsg::WriteFile { id, path: p, size, unchanged: None }).await;
    for _ in 0..(size >> 16) {
        owner.send(channel, ClientMsg::Data(vec![1; 1 << 16].into())).await;
    }
    let why = loop {
        match owner.recv().await {
            (c, ServerMsg::Failed { message, .. }) if c == channel => break message,
            (_, ServerMsg::Written { .. }) => panic!("written past its credit"),
            _ => {}
        }
    };
    assert!(why.contains("credit"), "{why}");
    owner.send(channel, ClientMsg::Close).await;
    // Neither left a file, or a temporary one.
    let left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The holders the daemon speaks to now, as `Status` says.
async fn holders(owner: &mut Conn) -> usize {
    match owner.ask(|id| ClientMsg::Status { id }).await.1 {
        ServerMsg::Status { status, .. } => status.holders.len(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn an_exec_that_fails_to_start_leaves_no_holder_behind() {
    use std::os::unix::fs::PermissionsExt as _;
    // SAFETY: geteuid has no memory effects.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: root enters a folder with no permissions, so nothing fails to start");
        return;
    }
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    // A folder the daemon sees but the command can't enter: the holder
    // fails to start it.
    let shut = scratch.0.join("shut");
    std::fs::create_dir(&shut).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
    let cwd = Some(shut.display().to_string());
    let refused_start = owner
        .ask(|id| match exec(id, &scratch.0, &["true"]) {
            ClientMsg::Exec { id, argv, env, stdin, timeout, .. } => {
                ClientMsg::Exec { id, argv, cwd, env, stdin, timeout }
            }
            other => other,
        })
        .await;
    assert!(matches!(refused_start, (0, ServerMsg::Error { .. })), "{refused_start:?}");
    // The next one ends, and then no holder is left.
    let (_, _, end) = owner.run(&scratch.0, &["true"]).await;
    assert_eq!(end.code, Some(0));
    eventually(WAIT, async || holds(holders(&mut owner).await == 0))
        .await
        .unwrap_or_else(|()| panic!("a holder is still there {WAIT:?} after its last exec ended"));
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// `pid` still runs (a zombie waiting to be reaped doesn't).
fn runs(pid: u32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    if unsafe { libc::kill(pid as i32, 0) } != 0 {
        return false;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let state = stat.rsplit_once(") ").map(|(_, rest)| rest.chars().next());
    state != Some(Some('Z'))
}

#[tokio::test]
async fn what_an_exec_started_in_a_session_of_its_own_is_gone_by_its_end() {
    if !Path::new("/usr/bin/setsid").exists() && !Path::new("/bin/setsid").exists() {
        eprintln!("skipped: no setsid here");
        return;
    }
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    // A child in a session of its own (so the session sweep misses it; an
    // in-process holder has no cgroups, so its token is what finds it),
    // then the command exits normally, printing the child's pid.
    let script = "setsid sh -c 'echo $$ > child; exec sleep 30' >/dev/null 2>&1 & \
                  i=0; while [ ! -s child ] && [ $i -lt 500 ]; do sleep 0.01; i=$((i+1)); done; cat child";
    let (out, _, end) = owner.run(&scratch.0, &["sh", "-c", script]).await;
    assert_eq!(end.code, Some(0), "{end:?}");
    let pid: u32 = String::from_utf8_lossy(&out).trim().parse().expect("the child's pid");
    // By `ExecEnded` it has been ended (reaping it may take a moment more).
    eventually(WAIT, async || holds(!runs(pid)))
        .await
        .unwrap_or_else(|()| panic!("the exec's child {pid} still runs after its end"));
}

#[tokio::test]
async fn reading_a_fifo_is_refused_at_once_and_holds_up_nothing() {
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    let fifo = scratch.0.join("pipe");
    let c = std::ffi::CString::new(fifo.display().to_string()).unwrap();
    // SAFETY: a valid NUL-terminated path in a scratch folder.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    // A read that opened it as a file would wait for a writer for good, so
    // its answer would never come (`ask` gives up after WAIT).
    let path = fifo.display().to_string();
    let why = refused(&owner.ask(|id| ClientMsg::ReadFile { id, path }).await.1);
    assert!(why.contains("isn't a regular file"), "{why}");
    let path = fifo.display().to_string();
    let edits = vec![yori_proto::Replace { old: "a".into(), new: "b".into() }];
    refused(&owner.ask(|id| ClientMsg::EditFile { id, path, edits, unchanged: None }).await.1);
    // Channel 0 carries on.
    let folder = scratch.0.display().to_string();
    let (_, listed) = owner.ask(|id| ClientMsg::ListFolder { id, path: folder }).await;
    assert!(matches!(listed, ServerMsg::Listing { .. }), "{listed:?}");
}

#[tokio::test]
async fn a_put_whose_sender_stopped_driving_meanwhile_is_refused_as_it_ends() {
    let scratch = Scratch::new();
    let d = daemon(&scratch.0).await;
    let mut owner = Conn::connect(&d, Grant::Machine).await;
    let (pair_id, pair) = session(&mut owner, &scratch.0, "pair").await;
    let session_id = d.session_id("pair").unwrap();
    let mut kai = Conn::connect(&d, Grant::sessions([(session_id, Role::Editor)])).await;
    let (_, attached) = kai.ask(|id| ClientMsg::Attach { id, terminal: pair.clone(), cols: 80, rows: 24 }).await;
    assert!(matches!(attached, ServerMsg::Attached { .. }), "{attached:?}");
    // Kai drives, and begins a put of 4 bytes.
    let terminal = pair.clone();
    let (channel, ready) = kai.ask(|id| ClientMsg::Put { id, terminal, name: "late.txt".into(), size: 4 }).await;
    assert!(matches!(ready, ServerMsg::Ready { .. }), "{ready:?}");
    kai.send(channel, ClientMsg::Data(b"ab".to_vec().into())).await;
    // Meanwhile the owner takes the terminal.
    let (owner_channel, _) = owner.ask(|id| ClientMsg::Attach { id, terminal: pair.clone(), cols: 80, rows: 24 }).await;
    let (_, taken) = owner.ask_on(owner_channel, |id| ClientMsg::TakeControl { id }).await;
    assert!(matches!(taken, ServerMsg::Done { .. }), "{taken:?}");
    kai.send(channel, ClientMsg::Data(b"cd".to_vec().into())).await;
    let why = loop {
        match kai.recv().await {
            (c, ServerMsg::Failed { message, .. }) if c == channel => break message,
            (c, ServerMsg::Written { .. }) if c == channel => panic!("written for someone no longer driving"),
            _ => {}
        }
    };
    assert!(why.contains("no longer driven by you"), "{why}");
    // SAFETY: geteuid has no memory effects.
    let folder = scratch.0.join(format!("tmp/yori-{}/put/{pair_id:016x}", unsafe { libc::geteuid() }));
    let left: Vec<_> =
        std::fs::read_dir(&folder).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "nothing put, no partial file: {left:?}");
}

/// `Update`: an owner of the machine asks
/// its daemon to update it, and the daemon starts its updater (here a
/// stand-in for `yori update`) detached, with the version and where to say
/// how it went; `LastUpdate` says so, then how it ended. A member may do
/// neither, a bad version is refused, and a daemon with no updater says
/// it can't.
#[tokio::test]
async fn an_owner_updates_the_machine_through_its_daemon_and_is_told_how_it_went() {
    let s = Scratch::new();
    let home = s.0.join("yori-home");
    std::fs::create_dir_all(&home).unwrap();
    // A stand-in updater: writes its arguments, then says it updated, in
    // one rename as the real one does (a report half written would read as
    // none).
    let updater = s.0.join("yori");
    std::fs::write(
        &updater,
        "#!/bin/sh\necho \"$@\" > \"$(dirname \"$0\")/asked\"\nprintf '{\"asked\":\"0.2.0\",\"started\":1,\"pid\":1,\"ended\":{\"Updated\":{\"version\":\"0.2.0+a1b2c3d\"}}}' > \"$4.new\"\nmv \"$4.new\" \"$4\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&updater, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut config = Config::new(Some(home.clone()), None, version::info("test"), Launch::InProcess, Vec::new());
    config.places = Places { home: s.0.clone(), put: s.0.join("tmp") };
    config.updater = Some(updater.clone());
    let d = Daemon::start(config).await.unwrap();

    let mut member = Conn::connect(&d, Grant::sessions([])).await;
    let (_, refused) = member.ask(|id| ClientMsg::Update { id, version: None }).await;
    assert!(
        matches!(refused, ServerMsg::Error { ref message, .. } if message.contains("only an owner")),
        "{refused:?}"
    );
    let (_, refused) = member.ask(|id| ClientMsg::LastUpdate { id }).await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "{refused:?}");

    let mut owner = Conn::connect(&d, Grant::Machine).await;
    let (_, never) = owner.ask(|id| ClientMsg::LastUpdate { id }).await;
    assert!(matches!(never, ServerMsg::LastUpdate { update: None, .. }), "never updated: {never:?}");
    let (_, bad) = owner.ask(|id| ClientMsg::Update { id, version: Some("0.2; rm -rf".into()) }).await;
    assert!(matches!(bad, ServerMsg::Error { ref message, .. } if message.contains("isn't a version")), "{bad:?}");
    let (_, done) = owner.ask(|id| ClientMsg::Update { id, version: Some("v0.2.0".into()) }).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    let ended = eventually(WAIT, async || {
        let (_, last) = owner.ask(|id| ClientMsg::LastUpdate { id }).await;
        let ServerMsg::LastUpdate { update: Some(report), .. } = last else { panic!("{last:?}") };
        report.ended.ok_or(())
    })
    .await
    .expect("it never said how it went");
    assert_eq!(ended, yori_proto::UpdateEnd::Updated { version: "0.2.0+a1b2c3d".into() });
    let asked = std::fs::read_to_string(s.0.join("asked")).unwrap();
    assert_eq!(asked.trim(), format!("update 0.2.0 --report {}", home.join("update.json").display()));
    assert!(home.join("update.log").is_file(), "its output goes beside the home");

    // An in-process daemon with no updater can't.
    let plain = daemon(&s.0).await;
    let mut owner = Conn::connect(&plain, Grant::Machine).await;
    let (_, cant) = owner.ask(|id| ClientMsg::Update { id, version: None }).await;
    assert!(matches!(cant, ServerMsg::Error { ref message, .. } if message.contains("can't update")), "{cant:?}");
}
