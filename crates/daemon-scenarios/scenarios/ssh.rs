//! The SSH bootstrap: Yori installs itself on
//! a server someone can reach by SSH, for their user and without root,
//! and the two machines are paired in the same step. Run again, it
//! updates the server with its terminals kept; told to remove itself, it
//! leaves the server as it was.
//!
//! The server is a container running sshd: a Linux with no glibc at
//! all (Alpine), so only the static build runs there, and no user manager,
//! so its daemon is started detached and the bootstrap says it won't
//! survive a reboot. A second server has stand-ins for a user manager: its unit
//! starts the daemon, and an update restarts it in place, so it stays the
//! unit's main process.

use crate::prelude::*;

/// S-036: SSH bootstrap installs and pairs a server.
#[scenario(id = "S-036", tags = ["ssh", "network", "cli"])]
async fn ssh_bootstrap_installs_and_pairs_a_server(w: &mut World) -> Result<()> {
    let laptop = w.machine("laptop").await?;
    let studio = w.server("studio").reached_from(&laptop).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    // `just server-builds` has put the static Linux build in her home.
    laptop.has_the_server_builds().await?;

    // First contact: ssh itself asks about studio's host key, and she
    // checks the fingerprint it shows before saying yes. What it does is
    // also written as it goes, a JSON line each.
    alice.connects_over_ssh_following_its_events(&studio).await?;
    alice.is_asked_about_the_host_key_of(&studio).await?;
    alice.trusts_the_host_key().await?;
    // The plan, before anything is changed there.
    alice.is_shown_the_plan_to_install_on(&studio).await?;
    studio.has_no_yori().await?;
    alice.confirms_the_plan().await?;
    // No user manager in the container: started detached, saying so.
    alice.is_told("won't survive a reboot").await?;
    alice.is_told_it_opens_in_an_editor_over_ssh_as(&studio, "alice@studio").await?;
    alice.is_told_it_installed_and_connected_to(&studio).await?;
    alice
        .sees_its_events(&[
            "reaching",
            "looked",
            "plan",
            "question go-on",
            "answer go-on",
            "step copy begin",
            "step copy done",
            "step start begin",
            "step start done",
            "step trust begin",
            "step trust done",
            "step record begin",
            "step record done",
            "step dial begin",
            "step dial done",
            "done installed",
        ])
        .await?;
    studio.runs_the_build_from(&laptop).await?;
    // One way: studio lets the laptop in, added by SSH; the laptop
    // dials studio and lets nobody in.
    studio.lets_in_exactly(&laptop).await?;
    laptop.dials_exactly_the_server(&studio).await?;
    laptop.lets_in_exactly(&[]).await?;
    // What she typed is how this home opens studio in an editor.
    laptop.opens_the_server_over_ssh_as(&studio, "alice@studio", None).await?;

    // She drives a terminal there from the laptop, over QUIC.
    let t = alice.starts_on_the_server(&studio).await?;
    alice.drives(&t).await?;
    alice.types(&t, "echo installed-$((6*7))\r").await?;
    alice.sees(&t, "installed-42").await?;
    alice.detach(&t).await?;

    // A new build: running it again updates studio, keeping the terminal;
    // run with the port given this time, the SSH address recorded is what
    // it was just run with.
    laptop.gets_new_server_builds().await?;
    alice.connects_over_ssh_giving_the_port(&studio).await?;
    alice.is_shown_the_plan_to_update(&studio).await?;
    alice.confirms_the_plan().await?;
    alice.is_told("1 terminal kept").await?;
    let port = studio.ssh_address().port();
    alice.is_told_it_opens_in_an_editor_over_ssh_as(&studio, &format!("alice@studio, port {port}")).await?;
    alice.is_told_it_updated_and_connected_to(&studio).await?;
    studio.runs_the_build_from(&laptop).await?;
    laptop.opens_the_server_over_ssh_as(&studio, "alice@studio", Some(port)).await?;
    alice.attaches_on_the_server(&studio, &t).await?;
    alice.sees(&t, "installed-42").await?;
    alice.types(&t, "echo kept-$((40+2))\r").await?;
    alice.sees(&t, "kept-42").await?;
    alice.detach(&t).await?;

    // Removing it says first what ends, then leaves studio as it was.
    alice.removes_yori_from(&studio).await?;
    alice.is_shown_what_removing_ends(&["alice/1"]).await?;
    alice.confirms_the_plan().await?;
    alice.is_told("removed Yori from studio").await?;
    studio.is_as_it_was().await?;
    laptop.dials_exactly(&[]).await?;

    // A server with a user manager (a stand-in: the container has none): its
    // user unit starts the daemon, and an update restarts it in place, the same
    // process, so it stays the unit's main process, and the terminal is kept
    // exactly.
    let lab = w.server("lab").reached_from(&laptop).await?;
    lab.fakes_a_user_manager().await?;
    alice.connects_over_ssh(&lab).await?;
    alice.is_asked_about_the_host_key_of(&lab).await?;
    alice.trusts_the_host_key().await?;
    alice.is_shown_the_plan_to_install_on(&lab).await?;
    alice.confirms_the_plan().await?;
    alice.is_told("started its daemon with the user unit yori-daemon.service").await?;
    alice.is_told("Run `loginctl enable-linger alice` there? [y/N]").await?;
    alice.answers("n").await?;
    alice.is_told_it_installed_and_connected_to(&lab).await?;
    lab.runs_its_daemon_as_the_units_main_process().await?;
    let u = alice.starts_on_the_server(&lab).await?;
    alice.drives(&u).await?;
    alice.types(&u, "echo unit-$((6*7))\r").await?;
    alice.sees(&u, "unit-42").await?;
    alice.detach(&u).await?;

    laptop.gets_new_server_builds().await?;
    alice.connects_over_ssh(&lab).await?;
    alice.is_shown_the_plan_to_update(&lab).await?;
    alice.confirms_the_plan().await?;
    alice.is_told("in place (pid ").await?;
    alice.is_told("1 terminal kept").await?;
    alice.is_told("Run `loginctl enable-linger alice` there? [y/N]").await?;
    alice.answers("n").await?;
    alice.is_told_it_updated_and_connected_to(&lab).await?;
    lab.runs_the_build_from(&laptop).await?;
    lab.runs_its_daemon_as_the_units_main_process().await?;
    alice.attaches_on_the_server(&lab, &u).await?;
    alice.sees(&u, "unit-42").await?;
    alice.types(&u, "echo still-$((40+2))\r").await?;
    alice.sees(&u, "still-42").await?;
    alice.detach(&u).await?;

    alice.removes_yori_from(&lab).await?;
    alice.is_shown_what_removing_ends(&["alice/1"]).await?;
    alice.confirms_the_plan().await?;
    alice.is_told("removed Yori from lab").await?;
    lab.is_as_it_was().await?;
    laptop.dials_exactly(&[]).await?;
    Ok(())
}
