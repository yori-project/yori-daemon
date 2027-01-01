//! Agent tools on a machine with no listening app.

use crate::prelude::*;
use yori_scenario::PROCESS_TIMEOUT;

const LIST_TOOLS: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;

/// S-183: Agent tools report no listening app and refuse setup in a scratch home.
#[scenario(id = "S-183", tags = ["cli", "agents", "network"])]
async fn agent_tools_in_a_scratch_home(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    offline_commands(&studio).await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let shell = start_mcp(&alice, &studio).await?;
    studio.restarts_onto_a_new_build().await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    check_reconnected_tools(&bob, &shell).await?;
    editor_cannot_show_changes(w, &bob, &shell).await?;
    scratch_home_refuses_setup(&studio).await
}

async fn offline_commands(studio: &Machine) -> Result<()> {
    for args in [vec!["open", "/bin/sh:2"], vec!["diff"]] {
        let said = studio.yori(&args, PROCESS_TIMEOUT).await?;
        said.exited(0)?;
        anyhow::ensure!(said.stdout.contains("no Yori app is currently listening"), "{}", said.stdout);
    }
    let layouts = studio.yori(&["layout", "list", "--json"], PROCESS_TIMEOUT).await?;
    layouts.exited(0)?;
    let listing: serde_json::Value = serde_json::from_str(&layouts.stdout)?;
    anyhow::ensure!(listing["app_running"] == false && listing["built_in"][0] == "yori", "{listing}");
    let hidden = studio.yori(&["layout", "check", ".draft"], PROCESS_TIMEOUT).await?;
    hidden.exited(1)?;
    anyhow::ensure!(hidden.stderr.contains("single layout name"), "{}", hidden.stderr);
    Ok(())
}

async fn start_mcp(alice: &Person, studio: &Machine) -> Result<Terminal> {
    let shell = alice.start(studio, "dev", Program::Shell).await?;
    alice.attach(&shell).await?;
    let serve = "yori mcp | while read -r reply; do case $reply in \
        *open_file*list_layouts*layout_guide*check_layout*switch_layout*) echo listed=$((n+=1));; \
        *app_running*false*built_in*) echo layouts-'offline';; *) echo tools-missing;; esac; done";
    alice.types(&shell, &format!("{serve}\r{LIST_TOOLS}\r")).await?;
    alice.sees(&shell, "listed=1").await?;
    Ok(shell)
}

async fn check_reconnected_tools(bob: &Person, shell: &Terminal) -> Result<()> {
    bob.attach(shell).await?;
    bob.types(shell, &format!("{LIST_TOOLS}\r")).await?;
    bob.sees(shell, "listed=2").await?;
    let layouts = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_layouts"}}"#;
    bob.types(shell, &format!("{layouts}\r")).await?;
    bob.sees(shell, "layouts-offline").await
}

async fn editor_cannot_show_changes(w: &mut World, bob: &Person, shell: &Terminal) -> Result<()> {
    let other = w.machine("other").await?;
    let invite = bob.invites(shell, Role::Editor).await?;
    let kai = w.person("kai").on(&other).joins_with(&invite, shell).await?;
    let member = kai.starts_another(shell, Program::Shell).await?;
    kai.attach(&member).await?;
    kai.types(&member, "yori diff; echo asked=$?\r").await?;
    kai.sees(&member, "asked=1").await
}

async fn scratch_home_refuses_setup(studio: &Machine) -> Result<()> {
    let setup = studio.yori(&["setup-agents"], PROCESS_TIMEOUT).await?;
    setup.exited(1)?;
    anyhow::ensure!(setup.stderr.contains("scratch"), "{}", setup.stderr);
    Ok(())
}
