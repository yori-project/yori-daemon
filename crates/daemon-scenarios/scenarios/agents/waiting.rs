//! `yori wait`: it returns once the turn an agent owes has ended.

use crate::prelude::*;

/// S-075: `yori wait` returns 0 once a turn owed since the last `send` has ended, never before; 3 when it needs you, 4 when it failed, 5 when it exited, 124 at its timeout; a program that doesn't report is waited on until it exits; `--helpers` waits on every helper and returns at the first that needs you; each `--json` object's fields.
// Alice runs the stand-in agent on studio,
// attached; the harness, outside every terminal (a person's own script),
// sends it work and waits on it, reading each exit code and `--json`
// object. Its turns take a second, so a wait that didn't wait for the turn
// owed would see turn 0.
#[scenario(id = "S-075", tags = ["agents", "cli"])]
async fn yori_wait_returns_when_the_turn_owed_has_ended(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let agent = alice.start(&studio, "api", Program::ReportingAgent).await?;
    alice.attach(&agent).await?;
    alice.sees(&agent, "fake agent status: answered").await?;
    alice.types(&agent, "slow 1\r").await?;
    alice.sees(&agent, "fake agent turns take 1s").await?;
    let long = Duration::from_secs(60);
    let field = |j: &serde_json::Value, k: &str| j.get(k).cloned().unwrap_or(serde_json::Value::Null);

    // A send, then a wait: 0 once the turn it owes has ended.
    studio.yori(&["send", "api", "hello"], long).await?.exited(0)?;
    let said = studio.yori(&["wait", "api", "--json"], long).await?;
    let j = said.exited(0)?.json()?;
    for (k, v) in [("outcome", "finished"), ("address", "api/1"), ("state", "done")] {
        anyhow::ensure!(field(&j, k) == v, "{k} isn't {v:?}: {j}");
    }
    anyhow::ensure!(field(&j, "turn") == 1, "the turn owed is the first: {j}");
    anyhow::ensure!(field(&j, "id").as_str().is_some_and(|i| i.starts_with('#')), "its id: {j}");
    anyhow::ensure!(field(&j, "waited_secs").is_number(), "how long it waited: {j}");
    alice.sees(&agent, "fake agent done: hello").await?;

    // Needs you: 3, saying what for; answered, 0.
    studio.yori(&["send", "api", "ask permission"], long).await?.exited(0)?;
    let j = studio.yori(&["wait", "api", "--json"], long).await?.exited(3)?.json()?;
    anyhow::ensure!(field(&j, "outcome") == "needs_you" && field(&j, "needs") == "permission", "{j}");
    studio.yori(&["send", "api", "y"], long).await?.exited(0)?;
    studio.yori(&["wait", "api"], long).await?.exited(0)?;

    // Failed: 4.
    studio.yori(&["send", "api", "fail"], long).await?.exited(0)?;
    let j = studio.yori(&["wait", "api", "--json"], long).await?.exited(4)?.json()?;
    anyhow::ensure!(field(&j, "outcome") == "failed", "{j}");

    // Timed out: 124, a check-in; it carries on, and a wait after it sees
    // the turn end.
    studio.yori(&["send", "api", "slow 4"], long).await?.exited(0)?;
    studio.yori(&["send", "api", "long work"], long).await?.exited(0)?;
    let j = studio.yori(&["wait", "api", "--timeout", "1", "--json"], long).await?.exited(124)?.json()?;
    anyhow::ensure!(field(&j, "outcome") == "timed_out" && field(&j, "state") == "working", "{j}");
    studio.yori(&["wait", "api"], long).await?.exited(0)?;

    // Exited: 5, with its code.
    studio.yori(&["send", "api", "exit 7"], long).await?.exited(0)?;
    let j = studio.yori(&["wait", "api", "--json"], long).await?.exited(5)?.json()?;
    anyhow::ensure!(field(&j, "outcome") == "exited" && field(&j, "code") == 7, "{j}");

    // A program that doesn't report is waited on until it exits, said so.
    let quiet = alice.start(&studio, "quiet", Program::FakeAgent).await?;
    alice.attach(&quiet).await?;
    alice.sees(&quiet, "fake agent ready").await?;
    let waiting = studio.yori_in_background(&["wait", "quiet", "--json"], long);
    alice.types(&quiet, "\x03").await?;
    alice.sees(&quiet, "fake agent ended").await?;
    let said = waiting.await??;
    let j = said.exited(5)?.json()?;
    anyhow::ensure!(field(&j, "outcome") == "exited" && field(&j, "code") == 130, "{j}");
    anyhow::ensure!(said.stderr.contains("doesn't report"), "it said so on stderr: {}", said.stderr);

    // Every helper of the calling terminal (`--helpers`): done once each
    // is, and at the first that needs you.
    alice.subscribes(&studio).await?;
    let team = alice.start(&studio, "team", Program::ReportingAgent).await?;
    alice.attach(&team).await?;
    alice.sees(&team, "fake agent status: answered").await?;
    alice.types(&team, "helper --name one -- yori-fake-agent status\r").await?;
    alice.types(&team, "helper --name two -- yori-fake-agent status\r").await?;
    let (one, two) = (team.named_in_session("one"), team.named_in_session("two"));
    alice.is_told_agent(&one, Some(AgentState::Idle), None, 0).await?;
    alice.is_told_agent(&two, Some(AgentState::Idle), None, 0).await?;
    studio.yori(&["send", "team/one", "first"], long).await?.exited(0)?;
    studio.yori(&["send", "team/two", "second"], long).await?.exited(0)?;
    alice.types(&team, "wait --helpers\r").await?;
    alice.sees(&team, "fake agent waited: 0").await?;
    let shown = alice.screen(&team).unwrap_or_default().replace('\n', "");
    anyhow::ensure!(shown.contains("\"terminals\":[{"), "every helper's object: {shown}");
    studio.yori(&["send", "team/two", "slow 30"], long).await?.exited(0)?;
    studio.yori(&["send", "team/two", "a long one"], long).await?.exited(0)?;
    studio.yori(&["send", "team/one", "ask question"], long).await?.exited(0)?;
    alice.types(&team, "wait --helpers\r").await?;
    alice.sees(&team, "fake agent waited: 3").await?;
    Ok(())
}
