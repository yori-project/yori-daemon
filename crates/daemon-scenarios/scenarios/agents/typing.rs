//! An agent's keys: it types only between people's keys and never takes a
//! terminal from them.

use crate::prelude::*;

/// S-076: an agent's `send` waits for the person typing to pause and arrives whole, bracketed when the program asked, keys in its modes; refused while another person drives, nothing sent; with nobody driving it is delivered and nobody drives after; `read` prints the screen and history without an escape sequence; a Viewer may read and not send.
// Alice's agent, a shell in `api` on studio,
// sends to `api/2`, where `cat` echoes each line: Alice keeps typing there
// meanwhile, and the agent's text lands after her last key, a line of its
// own, never among her keys. In `api/3` a program turns on bracketed paste
// and application cursor keys: the agent's paste comes bracketed and `up`
// as that mode sends it. Kai, an Editor, is handed `api/2`: the agent's
// send is refused (exit 1, `driven_by`) and nothing arrives; with nobody
// driving, it is delivered and nobody drives after. `yori read --history`
// prints text only. Mia, a Viewer, reads `api/2` and is refused sending.
#[scenario(id = "S-076", tags = ["agents", "cli", "protocol", "network"])]
async fn an_agent_types_only_between_peoples_keys_and_never_takes_a_terminal(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let kai_box = w.machine("kai-box").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let agent = alice.start(&studio, "api", Program::Shell).await?;
    let target = alice.starts_another(&agent, Program::Cat).await?;
    alice.attach(&agent).await?;
    alice.attach(&target).await?;
    alice.drives(&target).await?;

    // She types; her agent sends meanwhile; she types more. The text
    // arrives once she has paused, after her keys, whole. Her keys go
    // back to back: a pause between them longer than the quiet second
    // (which a busy machine can make of any short wait) would let it in
    // between them.
    alice.types(&target, "one").await?;
    alice.types(&agent, "yori send api/2 'from the agent'; echo sent=$?\r").await?;
    alice.types(&target, "xxxx").await?;
    alice.sees(&agent, "sent=0").within(Duration::from_secs(40)).await?;
    alice.sees(&target, "onexxxxfrom the agent").await?;

    // Bracketed, as the program asked; a key in the program's mode.
    let modes = alice.starts_another(&agent, Program::Shell).await?;
    alice.attach(&modes).await?;
    // Sent once the program has asked for both modes and `cat -v` is
    // reading: a line typed then, never echoed by the terminal, comes back
    // only from `cat -v`.
    alice.types(&modes, "stty -echo; printf '\\033[?2004h\\033[?1h'; echo modes-$((1+1)); cat -v\r").await?;
    alice.sees(&modes, "modes-2").await?;
    alice.types(&modes, "ready\r").await?;
    alice.sees(&modes, "ready").await?;
    alice.types(&agent, "yori send api/3 pasted; echo pasted=$?\r").await?;
    alice.sees(&agent, "pasted=0").within(Duration::from_secs(40)).await?;
    alice.sees(&modes, "^[[200~pasted^[[201~").await?;
    alice.types(&agent, "yori keys api/3 up enter; echo keyed=$?\r").await?;
    alice.sees(&agent, "keyed=0").within(Duration::from_secs(40)).await?;
    alice.sees(&modes, "^[OA").await?;

    // Kai drives `api/2`: her agent's send is refused, saying who.
    let invite = alice.invites(&agent, Role::Editor).await?;
    let kai = w.person("kai").on(&kai_box).joins_with(&invite, &agent).await?;
    kai.attach(&target).await?;
    alice.hands_over(&target, &kai).await?;
    kai.drives(&target).await?;
    alice.types(&agent, "yori send api/2 refused --json; echo refused=$?\r").await?;
    alice.sees(&agent, "refused=1").within(Duration::from_secs(40)).await?;
    alice.sees(&agent, "\"why\":\"driven_by\"").await?;
    // Nobody driving: delivered, and still nobody drives.
    kai.detach(&target).await?;
    alice.sees_nobody_driving(&target).await?;
    alice.types(&agent, "yori send api/2 'nobody drove'; echo free=$?\r").await?;
    alice.sees(&agent, "free=0").within(Duration::from_secs(40)).await?;
    alice.sees(&target, "nobody drove").await?;
    alice.sees_nobody_driving(&target).await?;
    alice.never_saw(&target, "refused")?;

    // `read`: the screen and its history, as text.
    let said = studio.yori(&["read", "api/2", "--history", "50"], Duration::from_secs(30)).await?;
    said.exited(0)?;
    anyhow::ensure!(said.stdout.contains("nobody drove") && said.stdout.contains("from the agent"), "{}", said.stdout);
    anyhow::ensure!(!said.stdout.contains('\u{1b}'), "no escape sequence: {:?}", said.stdout);
    let j = studio.yori(&["read", "api/2", "--json"], Duration::from_secs(30)).await?.exited(0)?.json()?;
    for k in ["lines", "history", "cursor", "cols", "rows", "title", "folder", "alternate", "agent", "outcome"] {
        anyhow::ensure!(j.get(k).is_some(), "`read --json` has no {k}: {j}");
    }

    // A Viewer may read, and may not send.
    let viewing = alice.invites(&agent, Role::Viewer).await?;
    let mia = w.person("mia").on(&kai_box).joins_with(&viewing, &agent).await?;
    let text = mia.reads(&target, 10).await?;
    anyhow::ensure!(text.lines.iter().any(|l| l.contains("nobody drove")), "{text:?}");
    let refused = mia.sends_as_an_agent(&target, "viewer").await?;
    anyhow::ensure!(refused == Some(yori_proto::Refusal::NotAllowed), "a viewer's send: {refused:?}");
    alice.never_saw(&target, "viewer")?;
    Ok(())
}
