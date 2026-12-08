//! Pairing: two machines that have never met trust each
//! other by matching a six-digit code, at the command line, found on the
//! run's LAN; and a man in the middle shows as two screens with different
//! codes, so nothing is paired.

use crate::prelude::*;

/// S-031: pairing on a LAN with matching codes.
#[scenario(id = "S-031", tags = ["fast", "network", "cli"])]
async fn pairing_on_a_lan_with_matching_codes(w: &mut World) -> Result<()> {
    let laptop = w.machine("laptop").await?;
    let studio = w.machine("studio").await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    // Studio trusts nobody: no port open, and nothing announced.
    studio.listens_on_no_port().await?;

    // Bob opens a pairing window at studio: it listens, and announces
    // itself on the run's LAN while the window is open.
    bob.opens_a_pairing_window().await?;
    // Alice looks for machines nearby from the laptop, finds studio by its
    // name and fingerprint, and picks it.
    alice.pairs_with_nearby(&studio).await?;

    // Both are told what pairing lets in, and shown the same code.
    alice.is_asked_whether_the_codes_match().await?;
    bob.is_asked_whether_the_codes_match().await?;
    alice.was_shown_the_same_code_as(&bob)?;
    let code = alice.code_shown()?;
    bob.says_the_codes_match().await?;
    alice.says_the_codes_match().await?;
    bob.is_told_it_paired_with("laptop").await?;
    alice.is_told_it_paired_with("studio").await?;

    // One way: studio lets the laptop in as an owner and keeps no
    // entry for dialing back; the laptop dials studio and lets nobody in.
    // Each side's file has exactly its entry.
    studio.lets_in_exactly(&[&laptop]).await?;
    studio.dials_exactly(&[]).await?;
    laptop.dials_exactly(&[&studio]).await?;
    laptop.lets_in_exactly(&[]).await?;

    // Alice drives a terminal on studio from the laptop, as its owner, at
    // the address she found it at (through the run's link).
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    alice.types(&t, "echo paired-$((6*7))\r").await?;
    alice.sees(&t, "paired-42").await?;

    // Neither daemon wrote the code, or its key, to its log.
    studio.logged_no_secrets(std::slice::from_ref(&code)).await?;
    laptop.logged_no_secrets(&[code]).await?;
    Ok(())
}

/// S-032: mismatched pairing codes refuse.
#[scenario(id = "S-032", tags = ["fast", "network", "cli"])]
async fn mismatched_pairing_codes_refuse(w: &mut World) -> Result<()> {
    let laptop = w.machine("laptop").await?;
    let studio = w.machine("studio").await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    // Mallory sits between them: the address Alice is given for studio is
    // his. He answers her as studio and pairs with studio himself.
    let mallory = w.machine("mallory").in_the_middle(&laptop, &studio).await?;

    bob.opens_a_pairing_window().await?;
    alice.pairs_at("studio", mallory.address_for(&laptop)?).await?;
    alice.is_asked_whether_the_codes_match().await?;
    bob.is_asked_whether_the_codes_match().await?;
    // Two TLS sessions, two codes: each screen shows its own session's
    // code with him, and they differ.
    mallory.made_the_codes_differ(&alice, &bob).await?;
    alice.was_shown_another_code_than(&bob)?;

    // They compare and say no: refused on both sides, nothing recorded.
    bob.says_the_codes_differ().await?;
    alice.says_the_codes_differ().await?;
    bob.is_told_nothing_was_paired().await?;
    alice.is_told_nothing_was_paired().await?;
    studio.lets_in_exactly(&[]).await?;
    studio.dials_exactly(&[]).await?;
    laptop.lets_in_exactly(&[]).await?;
    laptop.dials_exactly(&[]).await?;
    studio.has_no_trace_of(mallory.name(), mallory.key()).await?;
    laptop.has_no_trace_of(mallory.name(), mallory.key()).await?;
    let codes = [alice.code_shown()?, bob.code_shown()?];
    studio.logged_no_secrets(&codes).await?;
    laptop.logged_no_secrets(&codes).await?;
    Ok(())
}
