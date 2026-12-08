//! Who may write in a session's chat, and from where: everyone with a role,
//! Viewers too, once let in; at the command line as in the app; from inside a
//! terminal only one this machine's own user started, marked as from it; and
//! the session's history records none of it.

use crate::prelude::*;

/// S-125: a message from a key with no role, or not in the group, or with a chat key its device didn't sign, is refused; a Viewer's message goes.
// At the command line: Kai, who has a role in another session of
// studio's only, is refused writing to `pair` as for a session he may not
// see. Lin, an editor of `pair` whom nobody has let into its chat yet
// (Alice's chat is closed), is refused as waiting. Once Alice's chat is
// open again her client lets in Lin and Mia, a Viewer; it is studio's own
// device, so each is offered the chat, reads nothing of it, and accepts. Mia's
// message reaches everyone. A chat key its device didn't sign is refused by
// every device (the chat crate's `keys` and `talk` tests forge one; no
// client writes one).
#[scenario(id = "S-125", tags = ["chat", "network", "cli"])]
async fn only_those_in_the_chat_write_to_it_viewers_too(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let (laptop, desk, tower) = (w.machine("laptop").await?, w.machine("desk").await?, w.machine("tower").await?);
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    let other = alice.start(&studio, "other", Program::Shell).await?;
    alice.follows_the_chat(&t).await?;
    alice.says_in_the_chat(&t, "for the people in pair").await?;
    let invite = alice.invites(&other, Role::Editor).await?;
    let kai = w.person("kai").cli().on(&laptop).joins_with(&invite, &other).await?;
    let told = kai.is_refused_in_the_chat(&t, "may I?", "no_session").await?;
    anyhow::ensure!(told.contains("no session called \"pair\""), "refused otherwise: {told}");

    alice.stops_following_the_chat(&t).await?;
    let invite = alice.invites(&t, Role::Editor).await?;
    let lin = w.person("lin").cli().on(&desk).joins_with(&invite, &t).await?;
    lin.is_refused_in_the_chat(&t, "hello?", "waiting").await?;

    let invite = alice.invites(&t, Role::Viewer).await?;
    let mia = w.person("mia").cli().on(&tower).joins_with(&invite, &t).await?;
    mia.follows_the_chat(&t).await?;
    lin.follows_the_chat(&t).await?;
    alice.follows_the_chat(&t).await?;
    for person in [&mia, &lin] {
        person.is_offered_the_chat_by_its_machine(&t, &studio, &["for the people in pair"]).await?;
        person.accepts_the_machines_offer(&t, &studio).await?;
    }
    mia.sees_in_the_chat(&t, "for the people in pair").await?;
    lin.sees_in_the_chat(&t, "for the people in pair").await?;
    mia.says_in_the_chat(&t, "a viewer writes").await?;
    alice.sees_in_the_chat(&t, "a viewer writes").await?;
    lin.sees_in_the_chat(&t, "a viewer writes").await?;
    Ok(())
}
