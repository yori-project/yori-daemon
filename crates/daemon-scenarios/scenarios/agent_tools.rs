//! Agent tools on a machine with no listening app.

use crate::prelude::*;
use yori_scenario::PROCESS_TIMEOUT;

/// S-183: Agent tools report no listening app and refuse setup in a scratch home.
#[scenario(id = "S-183", tags = ["cli", "agents", "network"])]
async fn agent_tools_in_a_scratch_home(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    for args in [vec!["open", "/bin/sh:2"], vec!["diff"]] {
        let said = studio.yori(&args, PROCESS_TIMEOUT).await?;
        said.exited(0)?;
        anyhow::ensure!(said.stdout.contains("no Yori app is currently listening"), "{}", said.stdout);
    }
    let alice = w.person("alice").owner_on(&studio).await?;
    let shell = alice.start(&studio, "dev", Program::Shell).await?;
    alice.attach(&shell).await?;
    let list = r#"echo '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | yori mcp"#;
    alice.types(&shell, &format!("{list} | grep -q open_file; echo listed=$?\r")).await?;
    alice.sees(&shell, "listed=0").await?;
    let other = w.machine("other").await?;
    let invite = alice.invites(&shell, Role::Editor).await?;
    let kai = w.person("kai").on(&other).joins_with(&invite, &shell).await?;
    let member = kai.starts_another(&shell, Program::Shell).await?;
    kai.attach(&member).await?;
    kai.types(&member, "yori diff; echo asked=$?\r").await?;
    kai.sees(&member, "asked=1").await?;
    let setup = studio.yori(&["setup-agents"], PROCESS_TIMEOUT).await?;
    setup.exited(1)?;
    anyhow::ensure!(setup.stderr.contains("scratch"), "{}", setup.stderr);
    Ok(())
}
