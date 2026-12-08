//! An agent's helper programs: they belong to the agent that started them and
//! end with it.

use crate::prelude::*;

/// S-074: `yori run` starts a helper of the terminal it runs in, listed with its parent and starter, in no tab, its task arriving once it is ready; it ends with its parent, a helper of it too, unless `--outlive`; a member's agent's helpers are theirs to end, and it can't end the owner's terminals, reach another session or start one; outside every terminal `run` is refused.
// Alice runs the stand-in agent in
// `api` on studio. Inside it, `yori run --name t --task go -- …` starts a
// helper: listed as a helper of the agent, started by Alice, in no tab,
// and its task ("go") arrives once it reports it is ready. A helper of
// that helper, and another helper started with `--outlive`, follow. The
// agent ending ends its helper and the helper's own; the one started to
// outlive it runs on. Kai, an Editor of `api` from kai-box, runs a shell
// there: a helper started from it is Kai's, Kai's to end; it can't end
// Alice's terminal, read `web`, a session Kai isn't in, or start a
// session. Outside every terminal, `yori run` is bad usage (exit 2). A
// planned restart keeps each helper's parent.
#[scenario(id = "S-074", tags = ["agents", "cli", "protocol", "network"])]
async fn an_agents_helpers_belong_to_it_and_end_with_it(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let kai_box = w.machine("kai-box").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    alice.subscribes(&studio).await?;
    let agent = alice.start(&studio, "api", Program::ReportingAgent).await?;
    alice.attach(&agent).await?;
    alice.sees(&agent, "fake agent status: answered").await?;

    // A helper, with a task.
    alice.types(&agent, "helper --name t --task go -- yori-fake-agent status\r").await?;
    alice.sees(&agent, "fake agent ran: 0").await?;
    let helper = agent.named_in_session("t");
    alice.is_told_helper_of(&helper, &agent).await?;
    alice.is_told_started_by(&helper, "alice", true).await?;
    alice.is_told_in_no_tab(&helper).await?;
    // Its task arrived once it was ready: one turn, heard.
    alice.is_told_agent(&helper, Some(AgentState::Done), None, 1).await?;
    let read = studio.yori(&["read", "api/t"], Duration::from_secs(30)).await?;
    read.exited(0)?;
    if !read.stdout.contains("fake agent heard: go") {
        anyhow::bail!("the helper didn't hear its task:\n{}", read.stdout);
    }

    // A helper of the helper, and a helper that outlives its parent.
    alice.attach(&helper).await?;
    alice.types(&helper, "helper --name n -- yori-fake-agent status\r").await?;
    let nested = agent.named_in_session("n");
    alice.is_told_helper_of(&nested, &helper).await?;
    alice.types(&agent, "helper --name o --outlive -- yori-fake-agent status\r").await?;
    let outlives = agent.named_in_session("o");
    alice.is_told_helper_of(&outlives, &agent).await?;
    alice.is_told_running(&outlives).await?;

    // The agent ending ends its helper and that one's own; not the one
    // started to outlive it.
    alice.types(&agent, "exit 0\r").await?;
    alice.is_told_ended(&agent).await?;
    alice.is_told_ended(&helper).await?;
    alice.is_told_ended(&nested).await?;
    alice.is_told_running(&outlives).await?;

    // Kai's agent: what it starts is Kai's.
    let invite = alice.invites(&outlives, Role::Editor).await?;
    let kai = w.person("kai").on(&kai_box).joins_with(&invite, &outlives).await?;
    let kais = kai.starts_another(&outlives, Program::Shell).await?;
    kai.attach(&kais).await?;
    kai.types(&kais, "yori run --name k -- yori-fake-agent status; echo kai-ran=$?\r").await?;
    kai.sees(&kais, "kai-ran=0").await?;
    let kais_helper = agent.named_in_session("k");
    alice.is_told_helper_of(&kais_helper, &kais).await?;
    alice.is_told_started_by(&kais_helper, "kai", false).await?;
    kai.types(&kais, "yori kill api/k; echo kai-ended=$?\r").await?;
    kai.sees(&kais, "kai-ended=0").await?;
    alice.is_told_ended(&kais_helper).await?;
    // Never Alice's terminal, another session, or a new one.
    kai.types(&kais, "yori kill api/o; echo kai-ended-alices=$?\r").await?;
    kai.sees(&kais, "kai-ended-alices=1").await?;
    let web = alice.start(&studio, "web", Program::Shell).await?;
    kai.types(&kais, "yori read web; echo kai-read-web=$?\r").await?;
    kai.sees(&kais, "kai-read-web=1").await?;
    kai.types(&kais, "yori new -- true; echo kai-new=$?\r").await?;
    kai.sees(&kais, "kai-new=1").await?;
    alice.is_told_running(&outlives).await?;
    alice.is_told_running(&web).await?;

    // Outside every terminal, `run` is bad usage: nothing started.
    studio.yori(&["run", "--", "true"], Duration::from_secs(30)).await?.exited(2)?;

    // A planned restart keeps the link.
    studio.restarts_onto_a_new_build().await?;
    let carol = w.person("carol").owner_on(&studio).await?;
    carol.subscribes(&studio).await?;
    carol.is_told_helper_of(&outlives, &agent).await?;
    carol.is_told_helper_of(&kais_helper, &kais).await?;
    Ok(())
}
