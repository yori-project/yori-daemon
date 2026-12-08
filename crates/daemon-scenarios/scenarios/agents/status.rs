//! What an agent reports about itself: the record the daemon keeps and tells.

use crate::prelude::*;

/// What is promised of each report: a subscriber hears it within 2 s.
const REPORT_HEARD: &str = "each report reaches a subscriber";

/// S-070: the daemon answers the status query with nobody attached, keeps the latest report, counts turns, clears on `clear` and exit, keeps it across a planned restart, and tells an attached client and every subscriber.
// Ben starts the stand-in agent; it asks
// whether the terminal takes status reports, is answered (by the daemon:
// protocol clients answer no query), and reports itself idle. Alice,
// attaching after that, is told it as it was; Ben then each change of the
// agent's own record as it happens, its turns counted as its state leaves
// `working`, and none for a sub-task's record. A planned restart keeps the
// record: Carol, attaching to the new daemon, is told it as it was. After
// a crash the query its holder replays isn't answered again. `clear`
// empties the record, and so does the program ending.
//
// Mia's app watches the laptop's sessions and
// attaches nothing; within 2 s of each report it is told the agent's
// status in the listing, who started it ("ben", her own person: the
// machine's owners are one) and how long its state has held, and its
// title and message. Kai, a member of another session, `api`, is told
// of `api` and never of the agent's. In `api`, a shell's own report stays
// while the shell has the foreground, even after another program of it
// ends; the stand-in agent run from that shell reports, and its records go
// once it has ended.
#[scenario(id = "S-070", tags = ["fast", "protocol", "network", "restart"])]
async fn the_daemon_keeps_an_agents_status(w: &mut World) -> Result<()> {
    let laptop = w.machine("laptop").await?;
    let kai_box = w.machine("kai-box").await?;
    // A subscriber hears each report within 2 s; waited for
    // with a loaded machine's headroom (`promised`).
    let soon = Duration::from_secs(2);
    let ben = w.person("ben").owner_on(&laptop).await?;
    let mia = w.person("mia").owner_on(&laptop).await?;
    mia.subscribes(&laptop).await?;
    let agent = ben.start(&laptop, "agent", Program::ReportingAgent).await?;
    ben.attach(&agent).await?;
    ben.sees(&agent, "fake agent status: answered").await?;
    mia.is_told_agent(&agent, Some(AgentState::Idle), None, 0).within_promise(soon, REPORT_HEARD).await?;
    mia.is_told_started_by(&agent, "ben", true).await?;
    let alice = w.person("alice").owner_on(&laptop).await?;
    alice.attach(&agent).await?;
    alice.sees_agent_status(&agent, Some(AgentState::Idle), None, 0, false).await?;

    // Each change of its own record, as it happens, with its turns; in the
    // listing too, for a subscriber with nothing attached.
    ben.types(&agent, "report state=working\r").await?;
    ben.sees_agent_status(&agent, Some(AgentState::Working), None, 0, true).await?;
    mia.is_told_agent(&agent, Some(AgentState::Working), None, 0).within_promise(soon, REPORT_HEARD).await?;
    mia.is_told_agent_held(&agent, 0, 2).await?;
    ben.types(&agent, "report state=done\r").await?;
    ben.sees_agent_status(&agent, Some(AgentState::Done), None, 1, true).await?;
    mia.is_told_agent(&agent, Some(AgentState::Done), None, 1).within_promise(soon, REPORT_HEARD).await?;
    // The same report again, and a sub-task's: no change of its own.
    ben.types(&agent, "report state=done\r").await?;
    ben.types(&agent, "report state=working:id=tests\r").await?;
    ben.sees(&agent, "fake agent reported: state=working:id=tests").await?;
    ben.sees_agent_statuses(&agent, 3).await?;
    // Its words: its title, then its message.
    ben.types(&agent, "title Fix the login bug\r").await?;
    mia.is_told_agent_says(&agent, Some("Fix the login bug"), None).within_promise(soon, REPORT_HEARD).await?;
    ben.types(&agent, "msg Run the database migration?\r").await?;
    mia.is_told_agent_says(&agent, Some("Fix the login bug"), Some("Run the database migration?"))
        .within_promise(soon, REPORT_HEARD)
        .await?;
    // A report replaces its record whole: a raw one says no words.
    ben.types(&agent, "report state=working\r").await?;
    mia.is_told_agent_says(&agent, None, None).within_promise(soon, REPORT_HEARD).await?;
    ben.types(&agent, "report state=blocked:kind=permission\r").await?;
    ben.sees_agent_status(&agent, Some(AgentState::Blocked), Some(AgentNeeds::Permission), 2, true).await?;
    mia.is_told_agent(&agent, Some(AgentState::Blocked), Some(AgentNeeds::Permission), 2)
        .within_promise(soon, REPORT_HEARD)
        .await?;
    let blocked = std::time::Instant::now();

    // Kai, a member of another session, hears nothing of it (D18).
    let api = ben.start(&laptop, "api", Program::Shell).await?;
    ben.attach(&api).await?;
    let invite = ben.invites(&api, Role::Editor).await?;
    let kai = w.person("kai").on(&kai_box).joins_with(&invite, &api).await?;
    kai.subscribes(&laptop).await?;
    kai.is_told_of(&api).await?;
    kai.is_told_started_by(&api, "ben", false).await?;
    kai.is_told_agent(&api, None, None, 0).await?;

    // A shell's own report stays while the shell has the foreground, even
    // after another of its programs has come and gone.
    ben.types(&api, "printf '\\033]7501;state=working:app=sh\\033\\\\'\r").await?;
    kai.is_told_agent(&api, Some(AgentState::Working), None, 0).within_promise(soon, REPORT_HEARD).await?;
    ben.types(&api, "/bin/echo shell-$((6*7))\r").await?;
    ben.sees(&api, "shell-42").await?;
    ben.types(&api, "/bin/echo again-$((7*8))\r").await?;
    ben.sees(&api, "again-56").await?;
    kai.is_told_agent(&api, Some(AgentState::Working), None, 0).await?;
    // A tool run from the shell reports, replacing the shell's record (its
    // state leaving `working`: a turn), asks with its words, and is
    // answered; once it ends, its records go.
    ben.types(&api, "yori-fake-agent status\r").await?;
    ben.sees(&api, "fake agent status: answered").await?;
    kai.is_told_agent(&api, Some(AgentState::Idle), None, 1).within_promise(soon, REPORT_HEARD).await?;
    ben.types(&api, "title Deploy the docs\r").await?;
    ben.types(&api, "ask question\r").await?;
    ben.sees(&api, "fake agent asked: question").await?;
    kai.is_told_agent(&api, Some(AgentState::Blocked), Some(AgentNeeds::Question), 1)
        .within_promise(soon, REPORT_HEARD)
        .await?;
    kai.is_told_agent_says(&api, Some("Deploy the docs"), None).await?;
    ben.types(&api, "y\r").await?;
    ben.sees(&api, "fake agent was answered").await?;
    kai.is_told_agent(&api, Some(AgentState::Done), None, 2).within_promise(soon, REPORT_HEARD).await?;
    ben.types(&api, "exit 0\r").await?;
    ben.sees(&api, "fake agent exits 0").await?;
    kai.is_told_agent(&api, None, None, 0).within_promise(soon, REPORT_HEARD).await?;
    kai.was_never_told_of(&agent)?;

    // A planned restart keeps it: told as it was, never as a change;
    // and how long it has held carries on.
    laptop.restarts_onto_a_new_build().await?;
    let carol = w.person("carol").owner_on(&laptop).await?;
    carol.attach(&agent).await?;
    carol.sees_agent_status(&agent, Some(AgentState::Blocked), Some(AgentNeeds::Permission), 2, false).await?;
    carol.subscribes(&laptop).await?;
    let held = blocked.elapsed().as_secs().saturating_sub(1);
    carol.is_told_agent(&agent, Some(AgentState::Blocked), Some(AgentNeeds::Permission), 2).await?;
    carol.is_told_agent_held(&agent, held, held + 60).await?;

    // A crash: its holder replays the output it kept, the query among it.
    // The new daemon never heard it asked, so it doesn't answer now: a late
    // answer would land in the agent's input, before what Dan types.
    laptop.daemon_crashes().await?;
    laptop.daemon_starts_again().await?;
    let dan = w.person("dan").owner_on(&laptop).await?;
    dan.attach(&agent).await?;
    dan.types(&agent, "report state=working:app=after-the-crash\r").await?;
    dan.sees(&agent, "fake agent reported: state=working:app=after-the-crash").await?;
    dan.never_saw(&agent, "fake agent heard:")?;
    dan.sees_agent_status(&agent, Some(AgentState::Working), None, 2, true).await?;

    // `clear` empties it; the program ending does too.
    dan.types(&agent, "report state=clear\r").await?;
    dan.sees_agent_status(&agent, None, None, 3, true).await?;
    dan.types(&agent, "report state=working\r").await?;
    dan.sees_agent_status(&agent, Some(AgentState::Working), None, 3, true).await?;
    dan.subscribes(&laptop).await?;
    dan.is_told_agent(&agent, Some(AgentState::Working), None, 3).await?;
    dan.types(&agent, "\x03").await?;
    dan.sees_ended(&agent).await?;
    dan.is_told_agent(&agent, None, None, 0).within_promise(soon, REPORT_HEARD).await?;
    let erin = w.person("erin").owner_on(&laptop).await?;
    erin.attach(&agent).await?;
    erin.sees(&agent, "fake agent ended").await?;
    erin.sees_agent_statuses(&agent, 0).await?;
    Ok(())
}
