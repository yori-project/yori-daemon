//! What is kept of a session's chat, and where: the session's machine holds
//! only ciphertext, for those away, and no chat key; each home's client keeps
//! the chat it read, and lets an ended session's go 30 days on.

use crate::prelude::*;

/// S-123: nothing a daemon keeps, on any machine, holds a message in the clear or a chat key; a device away gets what it missed when its client comes back.
// Alice (studio) and Kai (laptop) chat, once Kai accepts the offer of it
// from studio's own device, which let him in. Kai closes his chat;
// what Alice says meanwhile waits at studio, and his next `yori chat`
// reads it, in the chat's order. On both machines nothing the daemon keeps (everything
// under the home but the clients' chat folder) holds a word of it or
// either home's chat key, though studio's daemon relayed every message.
#[scenario(id = "S-123", tags = ["chat", "network", "cli"])]
async fn no_daemon_keeps_a_message_or_a_chat_key_and_a_device_away_catches_up(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.follows_the_chat(&t).await?;
    let invite = alice.invites(&t, Role::Editor).await?;
    let kai = w.person("kai").cli().on(&laptop).joins_with(&invite, &t).await?;
    kai.follows_the_chat(&t).await?;
    alice.says_in_the_chat(&t, "a secret plan").await?;
    kai.is_offered_the_chat_by_its_machine(&t, &studio, &["a secret plan"]).await?;
    kai.accepts_the_machines_offer(&t, &studio).await?;
    kai.sees_in_the_chat(&t, "a secret plan").await?;
    kai.says_in_the_chat(&t, "a second secret").await?;
    alice.sees_in_the_chat(&t, "a second secret").await?;

    kai.stops_following_the_chat(&t).await?;
    alice.says_in_the_chat(&t, "while you were away").await?;
    alice.says_in_the_chat(&t, "and once more").await?;
    let read = kai.reads_the_chat(&t).await?;
    anyhow::ensure!(read.code == Some(0), "kai's read ended {:?}: {}", read.code, read.stderr);
    let said = ["a secret plan", "a second secret", "while you were away", "and once more"];
    anyhow::ensure!(read.texts() == said, "kai read {:?}", read.texts());

    anyhow::ensure!(studio.relays_a_chat(), "studio's daemon keeps nothing of the chat it relays");
    let mut needles: Vec<Vec<u8>> = said.iter().map(|text| text.as_bytes().to_vec()).collect();
    for machine in [&studio, &laptop] {
        needles.push(machine.chat_key_secret()?.ok_or_else(|| anyhow::anyhow!("{} made no chat key", machine.name()))?);
    }
    for machine in [&studio, &laptop] {
        machine.daemon_keeps_none_of(&needles)?;
    }
    Ok(())
}
