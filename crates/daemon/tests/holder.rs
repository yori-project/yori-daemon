//! A holder on its own, spoken to over the holder protocol as a daemon
//! would: starting a program, relaying bytes, replaying from an offset,
//! refusing what it shouldn't take, and exiting once drained.

use std::os::unix::process::ExitStatusExt as _;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncWriteExt as _, DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::holder::Holder;
use yori_proto::holder::{self as hp, FromHolder, Held, Hello, ToHolder};
use yori_proto::{recv, send};

use crate::support;
use support::{eventually, holds};

const WAIT: Duration = Duration::from_secs(30);

/// A holder in this process, which runs on the short timers
/// ([`yori_proto::timers`]).
fn new_holder(version: &str, build: &str) -> Arc<yori_daemon::holder::Holder> {
    yori_proto::timers::use_short();
    yori_daemon::holder::Holder::new(version, build)
}

struct Daemonish {
    rd: hp::Reader<ReadHalf<DuplexStream>>,
    wr: hp::Writer<WriteHalf<DuplexStream>>,
    terminals: Vec<Held>,
    served: tokio::task::JoinHandle<anyhow::Result<()>>,
    /// The holder's limits, as it last said.
    limits: Option<hp::Limits>,
    /// How much input it said it wrote (`Wrote`, revision 6), in all.
    wrote: u64,
    /// Each terminal's foreground program it told (`Program`, revision 7), in order.
    programs: Vec<(u64, Option<yori_proto::Program>)>,
    /// Each terminal's foreground process's folder it told (`Folder`, revision 8), in order.
    folders: Vec<(u64, Option<String>)>,
    /// The folder each terminal's program started in (`StartedIn`,
    /// revision 9), in order.
    started_in: Vec<(u64, Option<String>)>,
}

async fn connect(holder: &Arc<Holder>) -> Daemonish {
    connect_at(holder, hp::REVISION).await
}

/// [`connect`] as a daemon of holder protocol `revision` (3 or later).
async fn connect_at(holder: &Arc<Holder>, revision: u32) -> Daemonish {
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    let served = tokio::spawn(holder.clone().serve(r, w));
    let (r, w) = tokio::io::split(ours);
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    send(&mut wr, &Hello { revision, ..Hello::new("0.1.0", "aaaaaaaaaaaa") }).await.unwrap();
    let hello: Hello = recv(&mut rd).await.unwrap().unwrap();
    assert_eq!((hello.generation, hello.build.as_str()), (hp::GENERATION, "aaaaaaaaaaaa"));
    let Some(FromHolder::Terminals(terminals)) = recv(&mut rd).await.unwrap() else { panic!("no terminal list") };
    // Revision 9: then the folder each started in.
    let mut started_in = Vec::new();
    if revision >= 9 {
        let Some(FromHolder::StartedFolders(folders)) = recv(&mut rd).await.unwrap() else { panic!("no folders") };
        started_in = folders.into_iter().map(|f| (f.id, f.folder)).collect();
    }
    // Revision 3: then its limits.
    let Some(FromHolder::Limits(limits)) = recv(&mut rd).await.unwrap() else { panic!("no limits") };
    Daemonish {
        rd,
        wr,
        terminals,
        served,
        limits: Some(limits),
        wrote: 0,
        programs: Vec::new(),
        folders: Vec::new(),
        started_in,
    }
}

/// Someone else says hello while a daemon is connected: what the holder
/// answers (its hello, then its first message).
async fn intrude(holder: &Arc<Holder>) -> (Hello, Option<FromHolder>) {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (r, w) = tokio::io::split(theirs);
    let served = tokio::spawn(holder.clone().serve(r, w));
    let (r, w) = tokio::io::split(ours);
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    send(&mut wr, &Hello { pid: 1, ..Hello::new("0.1.0", "intruder") }).await.unwrap();
    let hello: Hello = recv(&mut rd).await.unwrap().unwrap();
    let first = timeout(WAIT, recv(&mut rd)).await.expect("the holder answers within its busy wait").unwrap();
    assert!(timeout(WAIT, served).await.unwrap().unwrap().is_err(), "the holder refused it");
    (hello, first)
}

impl Daemonish {
    async fn send(&mut self, msg: ToHolder) {
        send(&mut self.wr, &msg).await.unwrap();
    }

    /// The next message, `Limits` aside (kept in `limits`).
    async fn next(&mut self) -> FromHolder {
        loop {
            let msg =
                timeout(WAIT, recv(&mut self.rd)).await.expect("the holder said nothing").unwrap().expect("it hung up");
            match msg {
                FromHolder::Limits(l) => self.limits = Some(l),
                // Revision 6: input written, counted.
                FromHolder::Wrote { bytes, .. } => self.wrote += bytes,
                // Revision 7: what runs in a terminal's foreground, kept.
                FromHolder::Program { id, program } => self.programs.push((id, program)),
                // Revision 8: the folder it is in, kept.
                FromHolder::Folder { id, folder } => self.folders.push((id, folder)),
                // Revision 3's `Spawned`, with when it started (and its cgroup).
                // (A program that ends at once may have no start time to read.)
                FromHolder::Started(s) => return FromHolder::Spawned { id: s.id, pid: s.pid },
                // Revision 9's, with the folder it started in, kept.
                FromHolder::StartedIn { started: s, folder } => {
                    self.started_in.push((s.id, folder));
                    return FromHolder::Spawned { id: s.id, pid: s.pid };
                }
                other => return other,
            }
        }
    }

    /// The next message that isn't output (which may still be arriving).
    async fn reply(&mut self) -> FromHolder {
        loop {
            match self.next().await {
                FromHolder::Output { .. } => {}
                other => return other,
            }
        }
    }

    /// Messages until it has told `n` programs in all (`next` keeps them).
    async fn programs_told(&mut self, n: usize) {
        while self.programs.len() < n {
            let msg =
                timeout(WAIT, recv(&mut self.rd)).await.expect("the holder said nothing").unwrap().expect("it hung up");
            match msg {
                FromHolder::Program { id, program } => self.programs.push((id, program)),
                FromHolder::Folder { id, folder } => self.folders.push((id, folder)),
                FromHolder::Limits(l) => self.limits = Some(l),
                FromHolder::Wrote { bytes, .. } => self.wrote += bytes,
                _ => {}
            }
        }
    }

    /// Output until `text` was seen; returns the offset it started at and the bytes.
    async fn output_until(&mut self, text: &str) -> (u64, Vec<u8>) {
        let mut first = None;
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains(text) {
            if let FromHolder::Output { at, bytes, .. } = self.next().await {
                first.get_or_insert(at);
                seen.extend(bytes);
            }
        }
        (first.unwrap_or(0), seen)
    }
}

/// Revision 8: a watching daemon is
/// told the folder a terminal's foreground process is in, read with its
/// program, even for a program that never prints; a revision 7 daemon
/// never is.
#[tokio::test]
async fn a_holder_tells_each_terminals_folder_only_to_a_daemon_that_reads_it() {
    let dir = std::env::temp_dir().join(format!("yori-holder-folder-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let there = dir.display().to_string();
    for revision in [hp::REVISION, 7] {
        let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
        let mut d = connect_at(&holder, revision).await;
        let mut spawn = spawn_cat(1);
        if let ToHolder::Spawn { cwd, .. } = &mut spawn {
            *cwd = Some(there.clone());
        }
        d.send(spawn).await;
        assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
        d.send(ToHolder::Watch { id: 1, from: 0 }).await;
        // Read with its program, a moment after it starts.
        d.programs_told(1).await;
        if d.programs[0].1.is_none() {
            d.programs_told(2).await;
        }
        d.send(ToHolder::Input { id: 1, bytes: b"echo\r".to_vec() }).await;
        d.output_until("echo").await;
        d.send(ToHolder::Kill { id: 1 }).await;
        while !matches!(d.next().await, FromHolder::Exited { .. }) {}
        let told: Vec<_> = d.folders.iter().filter(|(_, f)| f.is_some()).cloned().collect();
        assert_eq!(told, if revision >= 8 { vec![(1, Some(there.clone()))] } else { vec![] }, "revision {revision}");
        d.send(ToHolder::Forget { id: 1 }).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn spawn_cat(id: u64) -> ToHolder {
    ToHolder::Spawn {
        id,
        name: "demo".into(),
        command: "cat".into(),
        argv: Some(vec!["cat".into()]),
        cwd: None,
        env: vec![],
        cols: 80,
        rows: 24,
    }
}

#[tokio::test]
async fn a_holder_says_how_it_caps_each_terminal_only_to_a_daemon_that_reads_it() {
    // In this process there is no systemd scope: RLIMIT_NPROC, per user.
    yori_proto::timers::use_short();
    let holder = Holder::with_cap("0.1.0", "aaaaaaaaaaaa", 32, || Some(1));
    let mut d = connect(&holder).await;
    let l = d.limits.clone().unwrap();
    assert!(l.terminals.is_empty());
    assert!(
        matches!(&l.cap, hp::ProcessCap::Rlimit { max, why } if *max <= 32 && why.contains("systemd scope")),
        "{l:?}"
    );
    d.send(spawn_cat(1)).await;
    assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
    d.send(ToHolder::Input { id: 1, bytes: b"up\r".to_vec() }).await;
    d.output_until("up").await;
    let l = d.limits.clone().unwrap();
    assert_eq!(l.terminals.len(), 1, "{l:?}");
    assert!(!l.terminals[0].hit && matches!(l.terminals[0].cap, hp::ProcessCap::Rlimit { .. }), "{l:?}");
    d.send(ToHolder::Kill { id: 1 }).await;
    loop {
        if let FromHolder::Exited { .. } = d.next().await {
            break;
        }
    }
    d.send(ToHolder::Forget { id: 1 }).await;
    drop(d);

    // A revision 2 daemon is never sent `Limits` (revision 3): it couldn't read it.
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (r, w) = tokio::io::split(theirs);
    let _served = tokio::spawn(holder.clone().serve(r, w));
    let (r, w) = tokio::io::split(ours);
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    send(&mut wr, &Hello { revision: 2, ..Hello::new("0.1.0", "aaaaaaaaaaaa") }).await.unwrap();
    let _: Hello = recv(&mut rd).await.unwrap().unwrap();
    assert!(matches!(recv(&mut rd).await.unwrap(), Some(FromHolder::Terminals(_))));
    send(&mut wr, &spawn_cat(1)).await.unwrap();
    assert!(matches!(recv(&mut rd).await.unwrap(), Some(FromHolder::Spawned { id: 1, .. })));
    send(&mut wr, &ToHolder::Kill { id: 1 }).await.unwrap();
    send(&mut wr, &ToHolder::Watch { id: 1, from: 0 }).await.unwrap();
    loop {
        match timeout(WAIT, recv(&mut rd)).await.unwrap().unwrap() {
            Some(FromHolder::Exited { .. }) => break,
            Some(FromHolder::Limits(_)) => panic!("a revision 1 daemon was sent Limits"),
            _ => {}
        }
    }
    send(&mut wr, &ToHolder::Forget { id: 1 }).await.unwrap();
}

/// Revision 6: a watching daemon is told how much input was written to the
/// PTY (`Wrote`), every byte of it in the end, and a revision 5 daemon,
/// which couldn't read it, never is.
#[tokio::test]
async fn a_holder_says_how_much_input_it_wrote_only_to_a_daemon_that_reads_it() {
    for revision in [hp::REVISION, 5] {
        let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
        let mut d = connect_at(&holder, revision).await;
        d.send(spawn_cat(1)).await;
        assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
        d.send(ToHolder::Watch { id: 1, from: 0 }).await;
        let mut sent = 0;
        for line in ["one\r", "two\r", "three-and-last\r"] {
            d.send(ToHolder::Input { id: 1, bytes: line.as_bytes().to_vec() }).await;
            sent += line.len() as u64;
        }
        d.output_until("three-and-last").await;
        if revision >= 6 {
            // Written before cat read it, so told by the time its echo
            // comes, or just after.
            while d.wrote < sent {
                d.next().await;
            }
            assert_eq!(d.wrote, sent);
        }
        d.send(ToHolder::Kill { id: 1 }).await;
        while !matches!(d.next().await, FromHolder::Exited { .. }) {}
        assert_eq!(d.wrote, if revision >= 6 { sent } else { 0 }, "revision {revision}");
        d.send(ToHolder::Forget { id: 1 }).await;
    }
}

/// Revision 7: a watching daemon is told what runs in a
/// terminal's foreground once as its watch starts (nothing yet, here),
/// then by name once it is read (it doesn't change after), even for a
/// program that never prints; a revision 6 daemon never is.
#[tokio::test]
async fn a_holder_tells_each_terminals_program_only_to_a_daemon_that_reads_it() {
    for revision in [hp::REVISION, 6] {
        let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
        let mut d = connect_at(&holder, revision).await;
        d.send(spawn_cat(1)).await;
        assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
        d.send(ToHolder::Watch { id: 1, from: 0 }).await;
        let cat = yori_proto::Program { name: "cat".into(), script: None };
        if revision >= 7 {
            d.programs_told(1).await;
            if d.programs[0].1.is_none() {
                d.programs_told(2).await;
            }
            assert_eq!(d.programs.last(), Some(&(1, Some(cat.clone()))), "{:?}", d.programs);
        }
        // Output asks for another read; nothing changed, so nothing is told.
        d.send(ToHolder::Input { id: 1, bytes: b"echo\r".to_vec() }).await;
        d.output_until("echo").await;
        d.send(ToHolder::Kill { id: 1 }).await;
        while !matches!(d.next().await, FromHolder::Exited { .. }) {}
        let told: Vec<_> = d.programs.iter().filter(|(_, p)| p.is_some()).cloned().collect();
        assert_eq!(told, if revision >= 7 { vec![(1, Some(cat))] } else { vec![] }, "revision {revision}");
        d.send(ToHolder::Forget { id: 1 }).await;
    }
}

#[tokio::test]
async fn a_holder_relays_replays_and_exits_once_drained() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    assert!(d.terminals.is_empty());
    d.send(spawn_cat(1)).await;
    assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
    d.send(ToHolder::Input { id: 1, bytes: b"hello\r".to_vec() }).await;
    let (at, _) = d.output_until("hello").await;
    assert_eq!(at, 0);

    // Too big a size is refused, and so is a terminal id already in use.
    let huge = ToHolder::Resize { id: 1, cols: 60000, rows: 60000 };
    d.send(huge).await;
    let mut big = spawn_cat(2);
    if let ToHolder::Spawn { cols, .. } = &mut big {
        *cols = 5000;
    }
    d.send(big).await;
    assert!(matches!(d.reply().await, FromHolder::SpawnFailed { id: 2, reason } if reason.contains("outside")));
    d.send(spawn_cat(1)).await;
    assert!(matches!(d.reply().await, FromHolder::SpawnFailed { id: 1, reason } if reason.contains("already")));

    // An oversized frame ends that connection, not the holder or its program.
    d.wr.get_mut().write_all(&u32::try_from(hp::MAX_FRAME + 1).unwrap().to_be_bytes()).await.unwrap();
    assert!(timeout(WAIT, d.served).await.unwrap().unwrap().is_err());

    // The next daemon finds the terminal and replays from any offset.
    let mut d = connect(&holder).await;
    let held = &d.terminals[0];
    assert_eq!((held.id, held.name.as_str(), held.cols, held.exited), (1, "demo", 80, None));
    assert!(held.end >= 5, "{held:?}");
    d.send(ToHolder::Watch { id: 1, from: 2 }).await;
    let (at, bytes) = d.output_until("llo").await;
    assert_eq!(at, 2);
    assert!(bytes.starts_with(b"llo"), "{:?}", String::from_utf8_lossy(&bytes));

    // While a daemon is connected, anyone else who says hello is told the
    // holder is busy, and the daemon keeps it.
    let (hello, first) = intrude(&holder).await;
    assert_eq!(hello.instance, holder.instance());
    assert_eq!(first, Some(FromHolder::Busy));
    d.send(ToHolder::Input { id: 1, bytes: b"still-mine\r".to_vec() }).await;
    d.output_until("still-mine").await;

    // Once it leaves, the next daemon gets in.
    drop(d);
    let mut d = connect(&holder).await;

    d.send(ToHolder::Watch { id: 1, from: held_end(&d) }).await;
    d.send(ToHolder::Kill { id: 1 }).await;
    loop {
        if let FromHolder::Exited { id: 1, .. } = d.next().await {
            break;
        }
    }
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.expect("the holder is done once its last terminal is forgotten");
}

fn held_end(d: &Daemonish) -> u64 {
    d.terminals.first().map_or(0, |t| t.end)
}

#[tokio::test]
async fn a_watching_daemon_never_misses_output_however_much_the_program_writes() {
    // Three times what the holder keeps, written as fast as the program can:
    // the program has to wait for the daemon rather than lose bytes.
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let script = "head -c 3000000 /dev/zero | tr '\\0' x; printf '\\nall-%s\\n' done; exec cat";
    let mut spawn = spawn_cat(1);
    if let ToHolder::Spawn { argv, .. } = &mut spawn {
        *argv = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    }
    d.send(spawn).await;
    assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
    // A daemon slow to watch (it records the terminal first, and creates
    // queue in the holder): the program writes until the holder holds it
    // back, waiting for the watch from offset 0, rather than drop bytes.
    eventually(WAIT, async || holds(holder.held_back(1) > 0)).await.expect("the program was never held back");
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
    let mut next = 0u64;
    let mut tail = Vec::new();
    while !String::from_utf8_lossy(&tail).contains("all-done") {
        if let FromHolder::Output { at, bytes, .. } = d.next().await {
            assert_eq!(at, next, "output was skipped: expected offset {next}, got {at}");
            next = at + bytes.len() as u64;
            tail = bytes;
        }
    }
    assert!(next > 3_000_000, "{next}");
    d.send(ToHolder::Kill { id: 1 }).await;
    loop {
        if let FromHolder::Exited { id: 1, .. } = d.next().await {
            break;
        }
    }
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn ending_a_program_that_ignores_hangup_and_terminate_kills_it() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let script = "trap '' HUP TERM; echo stubborn-$((6*7)); while :; do sleep 1; done";
    let mut spawn = spawn_cat(1);
    if let ToHolder::Spawn { argv, .. } = &mut spawn {
        *argv = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    }
    d.send(spawn).await;
    assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
    d.output_until("stubborn-42").await;
    let asked = std::time::Instant::now();
    d.send(ToHolder::Kill { id: 1 }).await;
    // Hangup and terminate are ignored; the kill after them isn't.
    loop {
        if let FromHolder::Exited { id: 1, code } = d.next().await {
            assert_ne!(code, Some(0), "it was killed");
            break;
        }
    }
    let took = asked.elapsed();
    assert!(took >= 2 * yori_daemon::holder::kill_grace(), "hangup and terminate each had their grace: {took:?}");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_program_that_ends_on_hangup_ends_at_once() {
    // A grace far longer than a loaded machine could take to end it: had
    // its end waited for the grace (rather than its exit), it couldn't be
    // within WAIT.
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let grace = 4 * WAIT;
    holder.set_kill_grace(grace);
    let mut d = connect(&holder).await;
    d.send(spawn_cat(1)).await;
    assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
    let asked = std::time::Instant::now();
    d.send(ToHolder::Kill { id: 1 }).await;
    loop {
        if let FromHolder::Exited { id: 1, .. } = d.next().await {
            break;
        }
    }
    assert!(asked.elapsed() < grace, "no waiting once it has gone");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_daemon_of_another_generation_is_told_who_the_holder_is_and_nothing_else() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (r, w) = tokio::io::split(theirs);
    let served = tokio::spawn(holder.clone().serve(r, w));
    let (r, w) = tokio::io::split(ours);
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    let future = Hello { generation: hp::GENERATION + 1, ..Hello::new("9.0.0", "future") };
    send(&mut wr, &future).await.unwrap();
    let hello: Hello = recv(&mut rd).await.unwrap().unwrap();
    assert_eq!(hello.generation, hp::GENERATION);
    assert!(recv::<_, FromHolder>(&mut rd).await.unwrap().is_none(), "then it hangs up");
    assert!(served.await.unwrap().is_err());
    // It is still a working holder for its own generation.
    let mut d = connect(&holder).await;
    d.send(ToHolder::Retire).await;
    timeout(WAIT, holder.finished()).await.expect("an empty holder told to retire is done");
}

/// Start `script` (by `/bin/sh -c`) as terminal 1 and watch it.
async fn start_script(d: &mut Daemonish, script: &str) {
    let mut spawn = spawn_cat(1);
    if let ToHolder::Spawn { argv, .. } = &mut spawn {
        *argv = Some(vec!["/bin/sh".into(), "-c".into(), script.into()]);
    }
    d.send(spawn).await;
    assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
}

/// A process a test's program started outside the holder's reach: killed
/// when the test ends, passed or failed.
struct KillOnDrop(libc::pid_t);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        // SAFETY: a signal to a process this test's program started.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

/// The number printed after `marker` in `bytes`.
fn pid_after(bytes: &[u8], marker: &str) -> libc::pid_t {
    let text = String::from_utf8_lossy(bytes);
    let after = text.split(marker).nth(1).unwrap_or_default();
    after.chars().take_while(char::is_ascii_digit).collect::<String>().parse().expect("a pid")
}

/// Until `Exited` for terminal 1: its code, and the output seen before it.
async fn until_exited(d: &mut Daemonish) -> (Option<u32>, Vec<u8>) {
    let mut seen = Vec::new();
    loop {
        match d.next().await {
            FromHolder::Output { bytes, .. } => seen.extend(bytes),
            FromHolder::Exited { id: 1, code } => return (code, seen),
            _ => {}
        }
    }
}

#[tokio::test]
async fn ending_a_program_whose_child_still_holds_the_terminal_ends_it() {
    // The child leaves the program's session but keeps the PTY open, so the
    // PTY never says EOF: the terminal must still end with the program.
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    start_script(&mut d, &format!("{} sleep 300 & echo escaped-$!-end; exec sleep 300", setsid())).await;
    let (_, seen) = d.output_until("-end").await;
    let _escaped = KillOnDrop(pid_after(&seen, "escaped-"));
    d.send(ToHolder::Kill { id: 1 }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the terminal ended with its program");
    assert_ne!(code, Some(0));
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_program_that_exits_leaving_a_job_on_its_terminal_has_exited_with_its_last_output() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    start_script(&mut d, "sleep 300 & echo job-$!; echo last-words-$((40+2)); exit 3").await;
    let (code, seen) = timeout(WAIT, until_exited(&mut d)).await.expect("exited, though its job holds the PTY");
    // The hangup has normally ended the job already.
    let _job = KillOnDrop(pid_after(&seen, "job-"));
    assert_eq!(code, Some(3));
    assert!(String::from_utf8_lossy(&seen).contains("last-words-42"), "its last output was read first");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

// A terminal ends with its program, and so does everything it started: every
// process carrying its token.

use yori_daemon::holder::sweep;

/// Start `argv` as terminal 1 with a fresh token in its environment (and
/// `env`), and watch it. Returns the token.
async fn start_with_token(d: &mut Daemonish, argv: &[&str], env: &[(&str, &str)]) -> String {
    let token = sweep::new_token().unwrap();
    let mut vars = vec![(sweep::TOKEN_VAR.to_string(), token.clone())];
    vars.extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let spawn = ToHolder::Spawn {
        id: 1,
        name: "demo".into(),
        command: argv.join(" "),
        argv: Some(argv.iter().map(|a| a.to_string()).collect()),
        cwd: None,
        env: vars,
        cols: 80,
        rows: 24,
    };
    d.send(spawn).await;
    assert!(matches!(d.next().await, FromHolder::Spawned { id: 1, .. }));
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
    token
}

/// Ends whatever still carries a test's token when the test ends, passed
/// or failed: only that test's processes carry it.
struct SweepOnDrop(String);

impl Drop for SweepOnDrop {
    fn drop(&mut self) {
        sweep::sweep(&self.0, &[]);
    }
}

/// A command that runs the rest of its line in a new session: `setsid`
/// (Linux), or else a perl script of the same name written once into the
/// test's scratch directory (macOS has no `setsid` command), which fails
/// rather than run it in the old session. A path, so it goes in any
/// quoting.
fn setsid() -> String {
    if let Some(path) = ["/usr/bin/setsid", "/bin/setsid"].into_iter().find(|p| std::path::Path::new(p).exists()) {
        return path.to_string();
    }
    static SCRIPT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SCRIPT
        .get_or_init(|| {
            use std::os::unix::fs::PermissionsExt as _;
            let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("setsid");
            let text = "#!/usr/bin/perl\nuse POSIX;\nPOSIX::setsid() or die \"setsid: $!\\n\";\nexec @ARGV or die \"exec: $!\\n\";\n";
            // Written beside, then renamed over: other test binaries may be at it too.
            let tmp = path.with_extension(std::process::id().to_string());
            std::fs::write(&tmp, text).unwrap();
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(&tmp, &path).unwrap();
            path.to_str().unwrap().to_string()
        })
        .clone()
}

/// A `sleep` whose environment other processes can read, so the sweep can
/// find a token in it: the system's on Linux; on macOS a copy of it signed
/// anew, as macOS hides the environment of its own programs (the sweep's unit
/// tests pin that).
fn sleep_binary() -> &'static str {
    let system = ["/bin/sleep", "/usr/bin/sleep"].into_iter().find(|p| std::path::Path::new(p).exists()).unwrap();
    if !cfg!(target_os = "macos") {
        return system;
    }
    static COPY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    COPY.get_or_init(|| {
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("sleep");
        // Made beside, then renamed over: other test binaries may be at it too.
        let tmp = path.with_extension(std::process::id().to_string());
        std::fs::copy(system, &tmp).unwrap();
        let signed =
            std::process::Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(&tmp).status();
        assert!(signed.unwrap().success(), "signing a copy of {system}");
        std::fs::rename(&tmp, &path).unwrap();
        path.to_str().unwrap().to_string()
    })
}

/// A process this test started itself: killed and waited for when the
/// test ends, passed or failed.
struct ChildOnDrop(std::process::Child);

impl Drop for ChildOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Does `pid` carry `token` within a few seconds? Polled: while it execs,
/// a process reads for a moment as if it had no environment.
async fn soon_carries(token: &str, pid: libc::pid_t) -> bool {
    eventually(WAIT, async || holds(sweep::carrying(token, &[]).contains(&(pid as u32)))).await.is_ok()
}

/// The processes carrying any of `tokens` at any moment over the next
/// 300 ms (one look could miss a process in the middle of an exec).
fn anything_carries(tokens: &[&str]) -> Vec<u32> {
    let deadline = std::time::Instant::now() + Duration::from_millis(300);
    while std::time::Instant::now() < deadline {
        let found: Vec<u32> = tokens.iter().flat_map(|t| sweep::carrying(t, &[])).collect();
        if !found.is_empty() {
            return found;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Vec::new()
}

/// Is `pid` running (or a zombie nobody has reaped yet)?
fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// `pid` is gone within `WAIT`: killed, it may be a zombie until its
/// new parent reaps it.
async fn gone_soon(pid: libc::pid_t) -> bool {
    eventually(WAIT, async || holds(!alive(pid))).await.is_ok()
}

#[tokio::test]
async fn ending_a_program_ends_what_it_started_in_a_session_of_its_own() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let script = format!("{} {} 300 & echo escaped-$!-end; exec sleep 300", setsid(), sleep_binary());
    let token = start_with_token(&mut d, &["/bin/sh", "-c", &script], &[]).await;
    let _cleanup = SweepOnDrop(token.clone());
    let (_, seen) = d.output_until("-end").await;
    let escaped = pid_after(&seen, "escaped-");
    assert!(soon_carries(&token, escaped).await, "it carries the terminal's token");

    d.send(ToHolder::Kill { id: 1 }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the terminal ended");
    assert_ne!(code, Some(0));
    // By the time the exit is reported, everything it started has ended too.
    assert_eq!(sweep::carrying(&token, &[]), Vec::<u32>::new());
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_disowned_job_of_an_interactive_shell_ends_when_the_shell_exits() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let home = std::env::temp_dir();
    let home = home.to_str().unwrap();
    let env = [("HOME", home), ("HISTFILE", "/dev/null"), ("PS1", "$ ")];
    // `+H`: no history expansion, which bash 3.2 (macOS's) does to `$!-`.
    let token = start_with_token(&mut d, &["/bin/bash", "--norc", "--noprofile", "+H", "-i"], &env).await;
    let _cleanup = SweepOnDrop(token.clone());
    // Ignoring hangup and left behind by the shell: only the sweep ends it.
    // (The quotes keep the markers out of the shell's echo of the line.)
    let line = format!("nohup {} 300 >/dev/null 2>&1 & disown; echo j''ob-$!-en''ded\r", sleep_binary());
    d.send(ToHolder::Input { id: 1, bytes: line.as_bytes().to_vec() }).await;
    let (_, seen) = d.output_until("-ended").await;
    let job = pid_after(&seen, "job-");
    assert!(soon_carries(&token, job).await);

    d.send(ToHolder::Input { id: 1, bytes: b"exit 4\r".to_vec() }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the shell exited");
    assert_eq!(code, Some(4));
    assert!(!sweep::carrying(&token, &[]).contains(&(job as u32)), "the disowned job ended with the shell");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_daemon_the_program_started_by_forking_twice_ends_with_it() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    // The middle process exits at once, so the daemon is nobody's child.
    let script = format!(
        "pid=$(sh -c '{} {} 300 </dev/null >/dev/null 2>&1 & echo $!'); echo daemon-$pid-end; read line; exit 0",
        setsid(),
        sleep_binary()
    );
    let token = start_with_token(&mut d, &["/bin/sh", "-c", &script], &[]).await;
    let _cleanup = SweepOnDrop(token.clone());
    let (_, seen) = d.output_until("-end").await;
    let daemonised = pid_after(&seen, "daemon-");
    assert!(soon_carries(&token, daemonised).await);

    d.send(ToHolder::Input { id: 1, bytes: b"\r".to_vec() }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the program exited");
    assert_eq!(code, Some(0), "its own exit code, reported after the sweep");
    assert_eq!(sweep::carrying(&token, &[]), Vec::<u32>::new());
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_process_that_leaves_the_session_and_clears_its_environment_escapes() {
    // The accepted escape: nothing carries the token any more, and it
    // isn't in the terminal's session, so nothing reaches it.
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    // It says it has started (left the session, cleared its environment)
    // through a FIFO, before the program goes on.
    let dir = std::env::temp_dir().join(format!("yori-escape-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let started = dir.join("started");
    let c = std::ffi::CString::new(started.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let script = format!(
        "/usr/bin/env -i {} /bin/sh -c 'echo >{fifo}; exec {} 300' </dev/null >/dev/null 2>&1 & \
         read x <{fifo}; echo escaped-$!-end; read line; exit 0",
        setsid(),
        sleep_binary(),
        fifo = started.display()
    );
    let token = start_with_token(&mut d, &["/bin/sh", "-c", &script], &[]).await;
    let _cleanup = SweepOnDrop(token.clone());
    let (_, seen) = d.output_until("-end").await;
    let escaped = KillOnDrop(pid_after(&seen, "escaped-"));
    std::fs::remove_dir_all(&dir).unwrap();

    d.send(ToHolder::Input { id: 1, bytes: b"\r".to_vec() }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the program exited");
    assert_eq!(code, Some(0));
    assert!(alive(escaped.0), "it escaped, as documented");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_process_that_clears_its_environment_but_stays_in_the_session_ends_with_it() {
    // No token, ignoring hangup (so the PTY's hangup doesn't
    // end it), but still in the program's session: the sweep finds it there.
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let dir = std::env::temp_dir().join(format!("yori-stays-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let started = dir.join("started");
    let c = std::ffi::CString::new(started.to_str().unwrap()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let script = format!(
        "/usr/bin/env -i /bin/sh -c 'trap \"\" HUP; echo >{fifo}; exec {} 300' </dev/null >/dev/null 2>&1 & \
         read x <{fifo}; echo stayed-$!-end; read line; exit 0",
        sleep_binary(),
        fifo = started.display()
    );
    let token = start_with_token(&mut d, &["/bin/sh", "-c", &script], &[]).await;
    let _cleanup = SweepOnDrop(token.clone());
    let (_, seen) = d.output_until("-end").await;
    let stayed = KillOnDrop(pid_after(&seen, "stayed-"));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(!sweep::carrying(&token, &[]).contains(&(stayed.0 as u32)), "it cleared its environment");

    d.send(ToHolder::Input { id: 1, bytes: b"\r".to_vec() }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the program exited");
    assert_eq!(code, Some(0));
    assert!(gone_soon(stayed.0).await, "it was in the terminal's session, so it ended with it");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn only_a_process_carrying_exactly_the_terminals_token_is_ever_signalled() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let token = start_with_token(&mut d, &["/bin/sh", "-c", "echo started-end; read line; exit 0"], &[]).await;
    let _cleanup = SweepOnDrop(token.clone());
    d.output_until("started-end").await;

    // Processes of this test, outside the terminal: one with the exact
    // token (it ends with the terminal, wherever it came from), and near
    // misses, which never get a signal.
    let start = |vars: &[(String, String)]| {
        let mut cmd = std::process::Command::new(sleep_binary());
        cmd.arg("300").env_remove(sweep::TOKEN_VAR).stdin(std::process::Stdio::null());
        for (k, v) in vars {
            cmd.env(k, v);
        }
        ChildOnDrop(cmd.spawn().unwrap())
    };
    let var = sweep::TOKEN_VAR.to_string();
    let mut exact = start(&[(var.clone(), token.clone())]);
    let mut misses: Vec<_> = [
        vec![(var.clone(), sweep::new_token().unwrap())],
        vec![(var.clone(), format!("{token}0"))],
        vec![(var.clone(), token[1..].to_string())],
        vec![("OTHER".to_string(), format!("{var}={token}"))],
        vec![(format!("X{var}"), token.clone())],
        vec![],
    ]
    .iter()
    .map(|vars| start(vars))
    .collect();
    let found = sweep::carrying(&token, &[]);
    assert!(found.contains(&exact.0.id()), "{found:?}");
    for miss in &misses {
        assert!(!found.contains(&miss.0.id()), "{found:?}");
    }

    d.send(ToHolder::Input { id: 1, bytes: b"\r".to_vec() }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the program exited");
    assert_eq!(code, Some(0));
    // This test process (the harness, which the holder runs in) wasn't hit.
    assert!(exact.0.wait().unwrap().signal().is_some(), "the exact token's process was ended");
    for miss in &mut misses {
        assert!(miss.0.try_wait().unwrap().is_none(), "a near miss was signalled");
    }
    drop(misses);
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[test]
fn a_sweep_counts_each_process_once_however_many_signals_it_took() {
    // Three processes that ignore hangup and terminate, so each gets all
    // three signals: three processes, not nine signals.
    let token = sweep::new_token().unwrap();
    let _cleanup = SweepOnDrop(token.clone());
    let started: Vec<ChildOnDrop> = (0..3)
        .map(|_| {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", &format!("trap '' HUP TERM; echo ready; exec {} 30", sleep_binary())])
                .env(sweep::TOKEN_VAR, &token)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped());
            let mut child = cmd.spawn().unwrap();
            let mut ready = String::new();
            let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
            std::io::BufRead::read_line(&mut out, &mut ready).unwrap();
            ChildOnDrop(child)
        })
        .collect();
    assert_eq!(sweep::sweep(&token, &[]), started.len());
    assert_eq!(sweep::carrying(&token, &[]), Vec::<u32>::new());
}

#[tokio::test]
async fn a_process_caught_in_the_middle_of_its_execs_is_still_ended() {
    // The program leaves behind a process that ignores hangup and execs
    // several times before it settles, and exits at once: the sweep starts
    // while it is mid-exec, when one look can miss it. 40 terminals at
    // once (40 processes left behind at most, each ended on drop).
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let script = format!(
        "trap '' HUP; env env env env {} {} 3001 </dev/null >/dev/null 2>&1 & exit 0",
        setsid(),
        sleep_binary()
    );
    const TERMINALS: u64 = 40;
    let mut tokens = Vec::new();
    let mut exited = std::collections::BTreeSet::new();
    for id in 1..=TERMINALS {
        let token = sweep::new_token().unwrap();
        tokens.push(SweepOnDrop(token.clone()));
        let spawn = ToHolder::Spawn {
            id,
            name: format!("t{id}"),
            command: "exec chain".into(),
            argv: Some(vec!["/bin/sh".into(), "-c".into(), script.clone()]),
            cwd: None,
            env: vec![(sweep::TOKEN_VAR.to_string(), token)],
            cols: 80,
            rows: 24,
        };
        d.send(spawn).await;
        loop {
            match d.reply().await {
                FromHolder::Spawned { id: started, .. } if started == id => break,
                FromHolder::Exited { id, .. } => _ = exited.insert(id),
                other => panic!("{other:?}"),
            }
        }
        d.send(ToHolder::Watch { id, from: 0 }).await;
    }
    while exited.len() < TERMINALS as usize {
        if let FromHolder::Exited { id, .. } = timeout(WAIT, d.reply()).await.expect("every terminal exits") {
            exited.insert(id);
        }
    }
    // Every exit was reported after the sweep: nothing carries a token now.
    let survivors = anything_carries(&tokens.iter().map(|t| t.0.as_str()).collect::<Vec<_>>());
    assert!(survivors.is_empty(), "{} of {TERMINALS} left processes running: {survivors:?}", survivors.len());
    for id in 1..=TERMINALS {
        d.send(ToHolder::Forget { id }).await;
    }
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_successor_started_on_hangup_is_found_by_the_next_look_and_ended() {
    // A left-behind process that, when hung up, starts a successor (which
    // inherits the token, in a session of its own) and exits. The successor
    // is born after the first look, so only looking again before the next
    // step finds it.
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    let left = format!(
        "trap '{} {sleep} 3002 </dev/null >/dev/null 2>&1 & exit 0' HUP; echo tra''p-set; {sleep} 300 & wait",
        setsid(),
        sleep = sleep_binary()
    );
    // In a session of its own, so only the sweep's hangup reaches it (not
    // the one the system sends when the program, its session leader, exits).
    let program = format!("{} /bin/sh -c \"$LEFT\" </dev/null & read line; exit 0", setsid());
    let token = start_with_token(&mut d, &["/bin/sh", "-c", &program], &[("LEFT", &left)]).await;
    let _cleanup = SweepOnDrop(token.clone());
    d.output_until("trap-set").await;

    d.send(ToHolder::Input { id: 1, bytes: b"\r".to_vec() }).await;
    let (code, _) = timeout(WAIT, until_exited(&mut d)).await.expect("the program exited");
    assert_eq!(code, Some(0));
    let survivors = anything_carries(&[&token]);
    assert!(survivors.is_empty(), "the successor survived: {survivors:?}");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn the_daemon_spared_is_the_one_the_socket_says_never_the_pid_its_hello_claims() {
    // A connection whose hello claims to be the process of a decoy that
    // carries the terminal's token: the claim spares nothing, and the
    // decoy ends with the terminal. (The connection's real process, this
    // test, is spared by the socket's peer credentials.)
    let dir = std::env::temp_dir().join(format!("yori-peer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("holder.sock");
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    tokio::spawn(holder.clone().serve_unix(listener));

    let token = sweep::new_token().unwrap();
    let _cleanup = SweepOnDrop(token.clone());
    let mut decoy = std::process::Command::new(sleep_binary());
    decoy.arg("30").env(sweep::TOKEN_VAR, &token).stdin(std::process::Stdio::null());
    let mut decoy = ChildOnDrop(decoy.spawn().unwrap());

    let (r, w) = tokio::net::UnixStream::connect(&path).await.unwrap().into_split();
    std::fs::remove_dir_all(&dir).unwrap();
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    send(&mut wr, &Hello { pid: decoy.0.id(), ..Hello::new("0.1.0", "aaaaaaaaaaaa") }).await.unwrap();
    let _: Hello = recv(&mut rd).await.unwrap().unwrap();
    assert!(matches!(recv(&mut rd).await.unwrap(), Some(FromHolder::Terminals(_))));
    let spawn = ToHolder::Spawn {
        id: 1,
        name: "demo".into(),
        command: "exit".into(),
        argv: Some(vec!["/bin/sh".into(), "-c".into(), "exit 0".into()]),
        cwd: None,
        env: vec![(sweep::TOKEN_VAR.to_string(), token.clone())],
        cols: 80,
        rows: 24,
    };
    send(&mut wr, &spawn).await.unwrap();
    send(&mut wr, &ToHolder::Watch { id: 1, from: 0 }).await.unwrap();
    loop {
        let msg = timeout(WAIT, recv::<_, FromHolder>(&mut rd)).await.unwrap().unwrap().expect("it hung up");
        if let FromHolder::Exited { id: 1, .. } = msg {
            break;
        }
    }
    assert!(decoy.0.wait().unwrap().signal().is_some(), "the pid in the hello wasn't spared");
    send(&mut wr, &ToHolder::Forget { id: 1 }).await.unwrap();
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_nudge_is_finished_by_the_holder_even_if_its_daemon_goes_away_at_once() {
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    // The nudge gives the size back only when the test says, after the
    // program has seen the smaller one: a shell that runs its trap only
    // after both resizes (a busy machine) sees a single change, to the
    // size it had, and the smaller one never.
    let gate = holder.hold_nudges();
    let mut d = connect(&holder).await;
    // Says its size each time it changes.
    let script = "trap 'printf \"at-%s-rows \" $(stty size | cut -d\" \" -f1)' WINCH; \
                  printf ready-; while :; do sleep 1 & wait; done";
    start_script(&mut d, script).await;
    d.output_until("ready-").await;
    d.send(ToHolder::Nudge { id: 1 }).await;
    // The daemon is gone straight away (a crash, a handover).
    drop(d);

    let mut d = connect(&holder).await;
    d.send(ToHolder::Watch { id: 1, from: 0 }).await;
    // One row smaller, then its size again: the holder did both.
    d.output_until("at-23-rows").await;
    gate.add_permits(1);
    d.output_until("at-24-rows").await;
    d.send(ToHolder::Kill { id: 1 }).await;
    timeout(WAIT, until_exited(&mut d)).await.expect("ended");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

/// A private scratch directory `/tmp/yori-XXXXXX`, deleted on drop.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        Scratch(std::path::PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A terminal whose program, once it reads a line, writes three times what
/// the holder keeps and then makes `done`: it gets there only if nothing
/// holds it back (or a daemon reads it all). One daemon starts it, watches
/// it and goes; returns the next daemon, connected at `revision`, which
/// holds it back from then on.
async fn a_flood_waiting_for_the_next_daemon(holder: &Arc<Holder>, done: &std::path::Path, revision: u32) -> Daemonish {
    let mut d = connect(holder).await;
    let script =
        format!("printf 'waiting-'; read go; head -c 3000000 /dev/zero | tr '\\0' x; : > {}; exec cat", done.display());
    start_script(&mut d, &script).await;
    d.output_until("waiting-").await;
    drop(d);
    let next = connect_at(holder, revision).await;
    assert_eq!(next.terminals.len(), 1, "{:?}", next.terminals);
    next
}

/// Wait until `path` exists; false if it doesn't within `within`.
async fn appears_within(path: &std::path::Path, within: Duration) -> bool {
    eventually(within, async || holds(path.exists())).await.is_ok()
}

/// End terminal 1 from `d` and let the holder finish.
async fn end_and_forget(holder: &Arc<Holder>, mut d: Daemonish) {
    d.send(ToHolder::Watch { id: 1, from: u64::MAX }).await;
    d.send(ToHolder::Kill { id: 1 }).await;
    timeout(WAIT, until_exited(&mut d)).await.expect("ended");
    d.send(ToHolder::Forget { id: 1 }).await;
    timeout(WAIT, holder.finished()).await.unwrap();
}

#[tokio::test]
async fn a_terminal_the_daemon_releases_runs_on_at_once() {
    // A daemon that connects holds back every terminal it
    // finds until it watches it; one it can't show it releases at once,
    // long before the 30 s cap.
    let scratch = Scratch::new();
    let done = scratch.0.join("done");
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = a_flood_waiting_for_the_next_daemon(&holder, &done, hp::REVISION).await;
    d.send(ToHolder::Input { id: 1, bytes: b"go\r".to_vec() }).await;
    // Held back: it can't write more than the holder keeps.
    assert!(!appears_within(&done, Duration::from_millis(500)).await, "a terminal was not held back");
    d.send(ToHolder::Release { id: 1 }).await;
    assert!(appears_within(&done, WAIT).await, "a released terminal was still held back");
    end_and_forget(&holder, d).await;
}

#[tokio::test]
async fn a_terminal_a_daemon_never_watches_or_releases_runs_on_after_the_cap() {
    // A daemon that hangs, or one before revision 4 (which can't send
    // `Release`): the cap (the short timers' `adopt_hold`, long enough that
    // the half-second check below, after connecting and starting it, is
    // inside it on a loaded machine) still frees the program.
    let scratch = Scratch::new();
    let done = scratch.0.join("done");
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    assert!(yori_daemon::holder::adopt_hold() > Duration::from_secs(2), "{:?}", yori_daemon::holder::adopt_hold());
    let mut d = a_flood_waiting_for_the_next_daemon(&holder, &done, 3).await;
    d.send(ToHolder::Input { id: 1, bytes: b"go\r".to_vec() }).await;
    assert!(!appears_within(&done, Duration::from_millis(500)).await, "a terminal was not held back");
    assert!(appears_within(&done, WAIT).await, "the hold outlasted its cap");
    end_and_forget(&holder, d).await;
}

/// Revision 9: a daemon is told
/// the folder each terminal's program started in, with its start (the one
/// asked for when it is a folder, else the holder's home) and, connecting
/// later, with the terminal list; a revision 8 daemon, which couldn't read
/// either, is told `Started` as before.
#[tokio::test]
async fn a_holder_says_the_folder_a_program_started_in_only_to_a_daemon_that_reads_it() {
    let here = std::env::temp_dir().display().to_string();
    let home = std::env::var("HOME").ok();
    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect(&holder).await;
    for (id, cwd) in [(1, Some(here.clone())), (2, Some("/no/such/folder/here".to_string())), (3, None)] {
        let ToHolder::Spawn { name, command, argv, env, cols, rows, .. } = spawn_cat(id) else { unreachable!() };
        d.send(ToHolder::Spawn { id, name, command, argv, cwd, env, cols, rows }).await;
        assert!(matches!(d.next().await, FromHolder::Spawned { id: started, .. } if started == id));
    }
    let told = vec![(1, Some(here)), (2, home.clone()), (3, home)];
    assert_eq!(d.started_in, told);
    // A daemon that connects later is told them with the terminal list.
    drop(d);
    let mut d = connect(&holder).await;
    assert_eq!(d.started_in, told);
    for id in 1..=3 {
        d.send(ToHolder::Kill { id }).await;
        d.send(ToHolder::Forget { id }).await;
    }
    drop(d);

    let holder = new_holder("0.1.0", "aaaaaaaaaaaa");
    let mut d = connect_at(&holder, 8).await;
    d.send(spawn_cat(1)).await;
    let reply = timeout(WAIT, recv::<_, FromHolder>(&mut d.rd)).await.unwrap().unwrap();
    assert!(matches!(reply, Some(FromHolder::Started(hp::Started { id: 1, .. }))), "{reply:?}");
    d.send(ToHolder::Kill { id: 1 }).await;
    d.send(ToHolder::Forget { id: 1 }).await;
}
