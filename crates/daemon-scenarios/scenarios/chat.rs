//! Chat in a session at the command line: people chat
//! with `yori chat` from their own machines, each home's client doing
//! the cryptography, the session's machine relaying ciphertext. A
//! window following the chat (`yori chat <session> --follow`) stands for
//! a person's app open on it.

use crate::prelude::*;

/// S-122: two people in a session chat both ways; with a third, a group.
// Alice, at studio, keeps the chat of her session open (her home's client
// opens it: only an owner's device does) and invites Kai, at the laptop:
// her client lets him in as soon as he waits there, since she confirmed his
// join. Studio's own device let him in, so his home is
// offered the chat, apart, and reads nothing of it until he accepts. They write
// to each other, each reading the other. Bo, at the desk, joins the same way:
// the three are one group, each reading the other two, Bo the chat from before
// he came too: with Alice's chat closed, her `yori invite` lets him in and
// passes it to him.
#[scenario(id = "S-122", tags = ["chat", "network", "cli"])]
async fn two_people_in_a_session_chat_both_ways_with_a_third_a_group(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    let desk = w.machine("desk").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.follows_the_chat(&t).await?;
    let invite = alice.invites(&t, Role::Editor).await?;
    let kai = w.person("kai").cli().on(&laptop).joins_with(&invite, &t).await?;
    kai.follows_the_chat(&t).await?;
    alice.says_in_the_chat(&t, "hello kai").await?;
    kai.is_offered_the_chat_by_its_machine(&t, &studio, &["hello kai"]).await?;
    kai.accepts_the_machines_offer(&t, &studio).await?;

    kai.sees_in_the_chat(&t, "hello kai").await?;
    kai.says_in_the_chat(&t, "hello alice").await?;
    alice.sees_in_the_chat(&t, "hello alice").await?;

    // Alice's chat is closed as she invites Bo: her `yori invite` lets him
    // into the chat itself once he waits there, passes him the chat, and
    // says so before it ends.
    alice.stops_following_the_chat(&t).await?;
    let invite = alice.invites(&t, Role::Editor).await?;
    let bo = w.person("bo").cli().on(&desk).joins_with(&invite, &t).await?;
    alice.is_told_the_invite_waits_to_let_into_the_chat(&invite, "bo").await?;
    bo.follows_the_chat(&t).await?;
    alice.is_told_they_let_into_the_chat(&invite, "bo").await?;
    bo.is_offered_the_chat_by_its_machine(&t, &studio, &["hello kai", "hello alice"]).await?;
    bo.accepts_the_machines_offer(&t, &studio).await?;
    bo.sees_in_the_chat(&t, "hello alice").await?;
    alice.follows_the_chat(&t).await?;
    bo.says_in_the_chat(&t, "hello both").await?;
    alice.sees_in_the_chat(&t, "hello both").await?;
    kai.sees_in_the_chat(&t, "hello both").await?;
    kai.says_in_the_chat(&t, "welcome bo").await?;
    bo.sees_in_the_chat(&t, "welcome bo").await?;
    alice.sees_in_the_chat(&t, "welcome bo").await?;
    Ok(())
}

/// S-124: a newcomer, added by the client that let them in, sees the whole chat; one removed reads nothing sent after; a device the daemon asks to add without a client that let it in waits; each add and remove shows to everyone.
// Kai and Alice chat; Bo, invited by Alice, is added by her client and
// reads all they said before him. Alice's client is
// studio's own device, so each newcomer is offered the chat, apart, reads
// nothing of it, and accepts. Every window shows each device
// joining, by its fingerprint at least. Alice takes Kai's role away while
// his chat is closed: everyone sees him leave, his next `yori chat` is
// refused, and his home never holds what is said after. The tower,
// trusted on studio by hand as an owner's device (what `yori connect`
// does), waits: no client let it in. Alice lists it waiting and lets it in
// by hand; offered it as the others were, it accepts and reads the chat so
// far.
#[scenario(id = "S-124", tags = ["chat", "network", "cli"])]
async fn a_newcomer_sees_the_whole_chat_one_removed_reads_nothing_after_and_one_let_in_otherwise_waits(
    w: &mut World,
) -> Result<()> {
    let studio = w.machine("studio").await?;
    let (laptop, desk, tower) = (w.machine("laptop").await?, w.machine("desk").await?, w.machine("tower").await?);
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.follows_the_chat(&t).await?;
    let invite = alice.invites(&t, Role::Editor).await?;
    let kai = w.person("kai").cli().on(&laptop).joins_with(&invite, &t).await?;
    kai.follows_the_chat(&t).await?;
    let joined =
        |machine: &Machine| -> Result<String> { Ok(format!("{} joined the chat", machine.fingerprint_short()?)) };
    alice.sees_in_the_chat(&t, &joined(&laptop)?).await?;
    alice.says_in_the_chat(&t, "said before bo").await?;
    kai.is_offered_the_chat_by_its_machine(&t, &studio, &["said before bo"]).await?;
    kai.accepts_the_machines_offer(&t, &studio).await?;
    kai.says_in_the_chat(&t, "also before bo").await?;

    let invite = alice.invites(&t, Role::Viewer).await?;
    let bo = w.person("bo").cli().on(&desk).joins_with(&invite, &t).await?;
    bo.follows_the_chat(&t).await?;
    bo.is_offered_the_chat_by_its_machine(&t, &studio, &["said before bo", "also before bo"]).await?;
    bo.accepts_the_machines_offer(&t, &studio).await?;
    bo.sees_in_the_chat(&t, "said before bo").await?;
    bo.sees_in_the_chat(&t, "also before bo").await?;
    for person in [&alice, &kai] {
        person.sees_in_the_chat(&t, &joined(&desk)?).await?;
    }
    bo.sees_in_the_chat(&t, &format!("{} (you) joined the chat", desk.fingerprint_short()?)).await?;

    // Kai's role taken away while his chat is closed: everyone sees him
    // leave, and nothing said after reaches him.
    kai.stops_following_the_chat(&t).await?;
    studio.yori(&["trust", "rm", "kai", "--session", "pair", "--yes"], Duration::from_secs(30)).await?.exited(0)?;
    let left = format!("{} left the chat", laptop.fingerprint_short()?);
    alice.sees_in_the_chat(&t, &left).await?;
    bo.sees_in_the_chat(&t, &left).await?;
    alice.says_in_the_chat(&t, "after kai left").await?;
    bo.sees_in_the_chat(&t, "after kai left").await?;

    // The tower, trusted by hand: it waits until a person lets it in.
    w.pairs(&tower, &studio).await?;
    let dee = w.person("dee").cli().owner_on(&tower).await?;
    dee.follows_the_chat(&t).await?;
    dee.sees_in_the_chat(&t, "waits to be let in").await?;
    let listed = alice.lists_the_chat_devices(&t).await?;
    let tower_print = tower.device_key()?.public().fingerprint().hex();
    let waiting = listed["waiting"].as_array().cloned().unwrap_or_default();
    anyhow::ensure!(waiting.iter().any(|d| d["fingerprint"] == tower_print.as_str()), "tower isn't waiting: {listed}");
    // Her chat closed, `--add`'s own client passes the chat on, and its
    // connection is cut as it does: it waits for the machine, and ends
    // once the tower has all of it.
    alice.stops_following_the_chat(&t).await?;
    alice.lets_into_the_chat_with_the_pass_cut(&t, &tower_print[..8]).await?;
    alice.follows_the_chat(&t).await?;
    dee.is_offered_the_chat_by_its_machine(&t, &studio, &["said before bo", "after kai left"]).await?;
    dee.accepts_the_machines_offer(&t, &studio).await?;
    dee.sees_in_the_chat(&t, "after kai left").await?;
    for person in [&alice, &bo] {
        person.sees_in_the_chat(&t, &joined(&tower)?).await?;
    }
    dee.sees_in_the_chat(&t, &format!("{} (you) joined the chat", tower.fingerprint_short()?)).await?;
    let read = kai.reads_the_chat(&t).await?;
    anyhow::ensure!(
        read.code == Some(1) && !read.texts().iter().any(|text| text == "after kai left"),
        "{:?}",
        read.texts()
    );
    kai.never_saw_in_the_chat(&t, "after kai left")?;
    laptop.keeps_none_of_the_chat(&["after kai left"])?;
    Ok(())
}

/// S-135: a machine paired at the command line is let into a session's chat by the client of the window it paired through, and offered it by the machine.
// Alice keeps her session's chat open on studio and opens a pairing
// window there (`yori pair`); Dee, at the tower, pairs with studio
// (`yori pair --nearby`), both comparing the code: the tower is an owner
// of studio now, so in every session there. Her `yori pair` remembers it
// as let in, as the app's pairing does, and her chat lets it in by itself once
// it waits there. Studio's own device let it in, so Dee's home is offered the
// chat, apart, accepts, and reads it.
#[scenario(id = "S-135", tags = ["chat", "network", "cli"])]
async fn a_machine_paired_at_the_command_line_is_let_into_the_chat_by_the_client_it_paired_through(
    w: &mut World,
) -> Result<()> {
    let studio = w.machine("studio").await?;
    let tower = w.machine("tower").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let dee = w.person("dee").cli().owner_on(&tower).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.follows_the_chat(&t).await?;
    alice.says_in_the_chat(&t, "before the tower").await?;

    alice.opens_a_pairing_window().await?;
    dee.pairs_with_nearby(&studio).await?;
    dee.is_asked_whether_the_codes_match().await?;
    alice.is_asked_whether_the_codes_match().await?;
    dee.was_shown_the_same_code_as(&alice)?;
    alice.says_the_codes_match().await?;
    dee.says_the_codes_match().await?;
    alice.is_told_it_paired_with("tower").await?;
    dee.is_told_it_paired_with("studio").await?;

    dee.follows_the_chat(&t).await?;
    dee.is_offered_the_chat_by_its_machine(&t, &studio, &["before the tower"]).await?;
    dee.accepts_the_machines_offer(&t, &studio).await?;
    dee.sees_in_the_chat(&t, "before the tower").await?;
    dee.says_in_the_chat(&t, "hello from the tower").await?;
    alice.sees_in_the_chat(&t, "hello from the tower").await?;
    Ok(())
}
