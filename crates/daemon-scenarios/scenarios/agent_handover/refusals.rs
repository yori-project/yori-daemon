use super::{Owner, brief};
use crate::prelude::*;
use anyhow::Context as _;
use anyhow::ensure;
use yori_client::agent_handover::{HandoverError, HandoverSource};

pub(super) async fn before_launch(world: &mut World, owner: &Owner<'_>) -> Result<()> {
    let changed = owner.source("changed").await?;
    let reviewed = owner.observe(&changed).await?;
    owner.person.types(&changed, "cd other; echo changed-$((2+2))\r").await?;
    owner.person.sees(&changed, "changed-4").await?;
    refuse_launch(owner, reviewed, "source folder changed").await?;

    let stale = owner.source("stale").await?;
    let reviewed = owner.observe(&stale).await?;
    owner.person.ends(&stale).await?;
    owner.person.sees_ended(&stale).await?;
    refuse_launch(owner, reviewed, "source ended").await?;

    let shared = owner.source("shared").await?;
    let reviewed = owner.observe(&shared).await?;
    let guest = world.person("guest").joins(owner.machine, Role::Viewer).await?;
    guest.attach(&shared).await?;
    refuse_launch(owner, reviewed, "source became shared").await?;
    ensure!(owner.observe(&shared).await.is_err(), "shared source could be observed");
    Ok(())
}

async fn refuse_launch(owner: &Owner<'_>, source: HandoverSource, reason: &str) -> Result<()> {
    owner
        .person
        .step(format!("is refused handover because {reason}"), async {
            let before = owner.client.sessions_now();
            let result = owner.launch(source).await;
            ensure!(
                matches!(result, Err(HandoverError::Refused(_))),
                "changed source did not get a zero-effect refusal"
            );
            let after = owner.client.sessions_now();
            ensure!(before.len() == after.len(), "refused launch created a session");
            Ok(())
        })
        .await
}

pub(super) async fn replaced_target(owner: &Owner<'_>, source: &Terminal) -> Result<()> {
    let launched = owner.launch(owner.observe(source).await?).await?;
    let target = owner.target(source, &launched).await?;
    let _driving = owner.driving(&launched).await?;
    let screen = owner.person.screen(&target).context("destination screen missing")?;
    let process = super::super::printed_pid::pid_after(&screen, "fixture-pid ")?;
    owner.person.types(&target, "\x1c").await?;
    owner.person.sees(&target, "replacement-shell-ready").await?;
    owner
        .person
        .types(&target, "printf 'shell-replaced-%s pid %s ready-%s\\n' \"$((3+4))\" \"$$\" \"$((2+2))\"\r")
        .await?;
    owner.person.sees(&target, &format!("shell-replaced-7 pid {process} ready-4")).await?;
    let result = owner.client.paste_handover(&launched.target, brief()?).await;
    ensure!(matches!(result, Err(HandoverError::Refused(_))), "shell replacement accepted paste: {result:?}");
    owner.person.types(&target, "echo shell-alive-$((3+5))\r").await?;
    owner.person.sees(&target, "shell-alive-8").await?;
    owner.person.never_saw(&target, super::SENTINEL)?;
    Ok(())
}
