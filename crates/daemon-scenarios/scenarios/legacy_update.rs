//! A machine on release 0.1.1, whose protocols are legacy (the protocol
//! major before major 1), takes this build as an update and keeps
//! everything. Release 0.1.1 is fetched and checked as every released
//! run's release is (`Released`), pinned rather than the latest.
//!
//! 0.1.1's `yori update` takes only a release signed by the real release
//! key, so no run can serve it this build: the step it takes once its
//! fetch and checks pass (the build asked `yori restart --check` beside
//! the installed `yori`, renamed over it, and `yori restart`) is the
//! harness's, and the fetch and checks are 0.1.1's code, unchanged.

use super::printed_pid::pid_after;
use crate::prelude::*;
use crate::{FileNumbers, MachineFileNumbers as _, Released};
use anyhow::{Context as _, ensure};
use yori_proto::{Happened, HistoryEntry};
use yori_scenario::{Invite, PROCESS_TIMEOUT, yori_binary};

/// The release whose protocols are legacy.
pub(super) const LEGACY_RELEASE: &str = "0.1.1";

/// The numbers release 0.1.1 writes its files at: its state format, its
/// structure file's and its history's.
const LEGACY_FILES: FileNumbers = FileNumbers { state: 15, structure: 1, screen: 15, history: 2 };

/// The numbers this build writes them at: each kind's next number, the
/// first file major of the versioning flow.
const FILES_NOW: FileNumbers = FileNumbers { state: 16, structure: 2, screen: 16, history: 3 };

/// What Alice's program prints: a line that is hers alone, its pid, and
/// how the line ends, none of which the line she types holds as printed.
const MARKED: &str = "echo crossing-$((6*7)) pid-$$ end-$((2*3))\r";

/// How each line with a pid ends, as printed: seen, the pid before it is
/// whole, and a longer pid never matches a shorter one.
const LINE_END: &str = "end-6";

/// S-139: a machine on release 0.1.1 takes this build as an update and keeps every session, member, history, invite and running terminal.
#[scenario(id = "S-139", tags = ["restart", "released", "protocol"])]
async fn a_machine_on_0_1_1_takes_this_build_as_an_update(w: &mut World) -> Result<()> {
    let released = Released::fetched(LEGACY_RELEASE).await?;
    let studio = w.machine("studio").running(released.yori()).await?;
    takes_this_build_keeping_everything(w, &studio, &released).await
}

/// S-139: a machine on release 0.1.1 takes this build as an update and keeps every session, member, history, invite and running terminal.
// Its daemon started by its service manager, so it restarts in place.
#[scenario(id = "S-139", tags = ["restart", "released", "protocol"])]
async fn a_service_on_0_1_1_takes_this_build_in_place(w: &mut World) -> Result<()> {
    let released = Released::fetched(LEGACY_RELEASE).await?;
    let studio = w.machine("studio").running(released.yori()).started_by_its_service_manager().await?;
    takes_this_build_keeping_everything(w, &studio, &released).await
}

/// What studio had on 0.1.1, before it took this build.
struct Before {
    /// The terminal whose program runs on, and that program's pid.
    t: Terminal,
    program: String,
    /// The terminal whose program ended, its last screen kept.
    done: Terminal,
    /// The member of `t`'s session, at the laptop.
    bob: Person,
    /// `t`'s session's history.
    history: Vec<HistoryEntry>,
    /// An invite to `t`'s session as a viewer, still live.
    kept: Invite,
}

/// On `studio`, running 0.1.1: a session with a member, a history, a live
/// invite and a running program, and one whose program ended; then this
/// build installed as an update, without `--force`, after which every one
/// of them is there, the program still running in 0.1.1's holder with its
/// screen exact, and every file at this build's numbers.
async fn takes_this_build_keeping_everything(w: &mut World, studio: &Machine, released: &Released) -> Result<()> {
    let before = sets_up(w, studio).await?;
    studio.keeps_every_file_at(LEGACY_FILES)?;
    studio.installs_as_an_update(&yori_binary().await?).await?;
    studio.keeps_every_file_at(FILES_NOW)?;
    let carol = finds_everything(w, studio, &before).await?;
    the_invite_lets_someone_in(w, &carol, &before).await?;
    the_program_runs_on(&carol, studio, &before).await?;
    lists_the_holder_of(studio, released).await
}

/// Alice's terminals on `studio`, one running and one ended, Bob a member
/// from the laptop, the history that records them, and an invite nobody
/// has used.
async fn sets_up(w: &mut World, studio: &Machine) -> Result<Before> {
    let laptop = w.machine("laptop").await?;
    let alice = w.person("alice").owner_on(studio).await?;
    let (t, program) = runs_a_marked_program(&alice, studio).await?;
    let done = ends_a_terminal(&alice, studio).await?;
    let bob = joins_as_an_editor(w, &alice, &laptop, &t).await?;
    let history = alice.reads_the_session_history_of(&t).await?;
    holds_a_start_and_a_join(&history)?;
    let kept = alice.invites(&t, Role::Viewer).await?;
    Ok(Before { t, program, done, bob, history, kept })
}

/// Alice starts a terminal on `studio` running a program that prints a
/// line of its own and its pid: the terminal, and that pid.
async fn runs_a_marked_program(alice: &Person, studio: &Machine) -> Result<(Terminal, String)> {
    let t = alice.start(studio, "work", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.types(&t, MARKED).await?;
    alice.sees(&t, LINE_END).await?;
    let pid = pid_after(&alice.screen(&t).unwrap_or_default(), "crossing-42 pid-")?;
    Ok((t, pid))
}

/// Alice starts a terminal on `studio` whose shell prints a line and
/// exits: its last screen is kept.
async fn ends_a_terminal(alice: &Person, studio: &Machine) -> Result<Terminal> {
    let done = alice.start(studio, "done", Program::Shell).await?;
    alice.attach(&done).await?;
    alice.types(&done, "echo last-$((3*3)); exit 3\r").await?;
    alice.sees_ended(&done).await?;
    Ok(done)
}

/// Bob, a protocol person at `laptop`, joins `t`'s session as an editor
/// with a key code Alice gives him, and watches it.
async fn joins_as_an_editor(w: &mut World, alice: &Person, laptop: &Machine, t: &Terminal) -> Result<Person> {
    let invite = alice.invites(t, Role::Editor).await?;
    let bob = w.person("bob").on(laptop).joins_with(&invite, t).await?;
    alice.sees_member_trusted_as(&bob, t, Role::Editor).await?;
    bob.attach(t).await?;
    bob.sees(t, "crossing-42").await?;
    Ok(bob)
}

/// Carol, an owner, looks next: the member, his role, the history and the
/// ended terminal are as they were.
async fn finds_everything(w: &mut World, studio: &Machine, before: &Before) -> Result<Person> {
    let carol = w.person("carol").owner_on(studio).await?;
    carol.sees_members_trusted(&["bob"]).await?;
    carol.sees_member_trusted_as(&before.bob, &before.t, Role::Editor).await?;
    keeps_the_history(&carol.reads_the_session_history_of(&before.t).await?, &before.history)?;
    reads_the_kept_screen_of(&carol, &before.done).await?;
    Ok(carol)
}

/// `done` is still listed, and `carol`, attaching to it, reads its kept
/// last screen, exact, and sees it ended.
async fn reads_the_kept_screen_of(carol: &Person, done: &Terminal) -> Result<()> {
    carol.sees_terminal_listed(done).await?;
    carol.attach(done).await?;
    carol.sees(done, "last-9").await?;
    carol.sees_ended(done).await?;
    carol.was_shown_an_exact_screen(done)
}

/// Alice's invite is still live: Carol waits on it, and Dee, at the
/// desk, joins with its key code as a viewer.
async fn the_invite_lets_someone_in(w: &mut World, carol: &Person, before: &Before) -> Result<()> {
    let desk = w.machine("desk").await?;
    let kept = carol.waits_on(&before.kept).await?;
    let dee = w.person("dee").on(&desk).joins_with(&kept, &before.t).await?;
    carol.sees_member_trusted_as(&dee, &before.t, Role::Viewer).await
}

/// The program is the same, its screen exact: Carol types into it, and
/// Bob, a protocol person, connecting again, still a member, is shown it
/// exact too.
async fn the_program_runs_on(carol: &Person, studio: &Machine, before: &Before) -> Result<()> {
    let (t, program) = (&before.t, &before.program);
    carol.attach(t).await?;
    carol.sees(t, &format!("crossing-42 pid-{program} {LINE_END}")).await?;
    carol.was_shown_an_exact_screen(t)?;
    carol.types(t, "echo after-$((5*5)) pid-$$ end-$((2*3))\r").await?;
    let after = format!("after-25 pid-{program} {LINE_END}");
    carol.sees(t, &after).await?;
    before.bob.reconnects_to(studio).await?;
    before.bob.sees(t, &after).await?;
    before.bob.was_shown_an_exact_screen(t)
}

/// `history` records its terminal starting and a member joining.
fn holds_a_start_and_a_join(history: &[HistoryEntry]) -> Result<()> {
    let started = history.iter().any(|e| matches!(e.what, Happened::TerminalStarted { .. }));
    let joined = history.iter().any(|e| matches!(e.what, Happened::Joined { .. }));
    ensure!(started && joined, "the history records no start or no join: {history:?}");
    Ok(())
}

/// `now` holds every entry of `before`, unchanged.
fn keeps_the_history(now: &[HistoryEntry], before: &[HistoryEntry]) -> Result<()> {
    let lost: Vec<_> = before.iter().filter(|e| !now.contains(e)).collect();
    ensure!(lost.is_empty(), "the history lost {lost:?}; it holds {now:?}");
    Ok(())
}

/// `yori holders` on `studio` lists a holder of `released`, known by the
/// commit its signed list names (this build may say the same release
/// number), which keeps the terminal running.
async fn lists_the_holder_of(studio: &Machine, released: &Released) -> Result<()> {
    let said = studio.yori(&["holders"], PROCESS_TIMEOUT).await?;
    said.exited(0)?;
    // `holder <its version> (build <its build>)`, its version stamped
    // with its commit (`0.1.1+29069b3`).
    let of_the_release = |line: &str| {
        let version = line.strip_prefix("holder ").and_then(|rest| rest.split(' ').next()).unwrap_or_default();
        let version = yori_version::Version::parse(version);
        version.released && version.commit == Some(released.short_commit())
    };
    said.stdout.lines().find(|line| of_the_release(line)).map(|_| ()).with_context(|| {
        format!(
            "`yori holders` lists no holder of {} ({}):\n{}",
            released.version(),
            released.short_commit(),
            said.stdout
        )
    })
}
