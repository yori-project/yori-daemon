//! A checked end: ending a terminal only if nobody else is on it, and who
//! ended and removed it.
//!
//! Editors and viewers here, so the machine runs in-process.

use crate::prelude::*;

/// S-141: a checked end is refused while someone it doesn't name watches or drives the terminal, naming who is on it now, and ends the terminal once they are named; everyone on it is told who ended it and who removed it.
#[scenario(id = "S-141", tags = ["fast", "sharing", "protocol"])]
async fn a_checked_end_names_who_is_on_it_and_ends_it_once_they_are_named(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;
    let sam = w.person("sam").joins(&studio, Role::Viewer).await?;

    let api = alice.start(&studio, "api", Program::Shell).await?;
    let build = alice.starts_another(&api, Program::Cat).await?;
    alice.subscribes(&studio).await?;
    kai.subscribes(&studio).await?;
    sam.subscribes(&studio).await?;

    refused_until_everyone_on_it_is_named(&alice, &kai, &sam, &build).await?;
    everyone_is_told_who_ended_and_removed_it(&alice, &kai, &sam, &build).await?;
    a_member_names_the_owners_by_the_machines_name(&alice, &kai, &api).await?;

    // A program that exits by itself was ended by nobody.
    alice.attach(&api).await?;
    alice.types(&api, "exit 3\r").await?;
    kai.sees_ended_by(&api, None).await?;
    Ok(())
}

/// Kai watches `build` with Alice: her end naming nobody is refused,
/// naming him (never her own connection), and ends nothing; Sam watches
/// too: naming Kai alone is refused, naming both; naming both ends it.
async fn refused_until_everyone_on_it_is_named(
    alice: &Person,
    kai: &Person,
    sam: &Person,
    build: &Terminal,
) -> Result<()> {
    alice.attach(build).await?;
    kai.attach(build).await?;
    alice.is_refused_ending_checked(build, &[], &["kai"]).await?;
    alice.types(build, "still-running\r").await?;
    kai.sees(build, "still-running").await?;
    sam.attach(build).await?;
    alice.is_refused_ending_checked(build, &["kai"], &["kai", "sam"]).await?;
    alice.ends_checked(build, &["kai", "sam"]).await
}

/// Everyone is told who ended `build`, a member by this machine's name for
/// its owners; then who removed it, with who had ended it.
async fn everyone_is_told_who_ended_and_removed_it(
    alice: &Person,
    kai: &Person,
    sam: &Person,
    build: &Terminal,
) -> Result<()> {
    alice.sees_ended_by(build, Some("alice")).await?;
    kai.sees_ended_by(build, Some("studio")).await?;
    sam.sees_ended_by(build, Some("studio")).await?;
    alice.removes(build).await?;
    kai.is_told_removed_by(build, "studio", "studio").await?;
    sam.is_told_removed_by(build, "studio", "studio").await
}

/// Kai's own terminal, which Alice watches: his end naming nobody is
/// refused naming this machine's owners as one person, by its name;
/// naming them ends it, ended by him. `api`, which he didn't start, isn't
/// his to end.
async fn a_member_names_the_owners_by_the_machines_name(alice: &Person, kai: &Person, api: &Terminal) -> Result<()> {
    let kais = kai.starts_another(api, Program::Cat).await?;
    alice.attach(&kais).await?;
    kai.is_refused_ending_checked(&kais, &[], &["studio"]).await?;
    kai.ends_checked(&kais, &["studio"]).await?;
    alice.sees_ended_by(&kais, Some("kai")).await?;
    kai.is_not_allowed_to_end_checked(api).await
}
