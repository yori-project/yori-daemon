//! Microphone pass-through scenarios (M10i: S-222..S-225).

mod helpers;

use super::relay::{both_say_the_codes_match, paired_through_the_relay};
use crate::prelude::*;
use helpers::{attach_term, expect_mic_stopped, pcm_s16le_peak, start_shell, stream_tone, wait_event, wait_terminal};
use std::time::Duration;
use yori_client::mic::MicStopReason;
use yori_client::{Client, Event, SessionId};

const HOTEL_WIFI: u64 = 20_000_000;
const HOTEL_LATENCY: Duration = Duration::from_millis(30);

/// A remote Linux terminal with no host audio daemon captures a live passed
/// microphone stream via `parecord` and survives `yori restart` mid-recording.
#[scenario(id = "S-222", tags = ["restart", "protocol"])]
async fn a_linux_terminal_captures_passed_mic_and_survives_restart(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let dev = alice.start(&studio, "dev", Program::Shell).await?;
    alice.attach(&dev).await?;
    alice.drives(&dev).await?;

    // Terminal has Yori's virtual microphone environment.
    alice.types(&dev, "echo pulse=$PULSE_SERVER alsa=$ALSA_CONFIG_PATH self=$YORI_MIC_SELF\r").await?;
    alice.sees(&dev, "self=1").await?;

    let client = Client::connect(studio.home()).await?;
    let (tid, mic_ready) = wait_terminal(&client, "dev", 1).await?;
    anyhow::ensure!(mic_ready, "new Linux terminal must report mic_ready=true");
    let mut att = attach_term(&client, &tid).await?;
    wait_event(&mut att, Duration::from_secs(3), |e| matches!(e, Event::Driver(_))).await?;

    // Start real parecord inside the terminal; verify MicRecording(true).
    let out = studio.home().join("captured.raw");
    let cmd = format!("parecord --raw --format=s16le --rate=16000 --channels=1 {} & echo rec_pid=$!\r", out.display());
    alice.types(&dev, &cmd).await?;
    alice.sees(&dev, "rec_pid=").await?;
    wait_event(&mut att, Duration::from_secs(5), |e| matches!(e, Event::MicRecording(true))).await?;

    // Stream 440 Hz Opus CBR and verify parecord captured audible audio.
    let session = att.mic_start().await?;
    wait_event(&mut att, Duration::from_secs(3), |e| matches!(e, Event::MicBy(Some(m)) if m.is_you)).await?;
    stream_tone(&session, 1, 25).await?;
    tokio::time::sleep(Duration::from_millis(120)).await;
    let (bytes_before, peak_before) = pcm_s16le_peak(&out)?;
    anyhow::ensure!(peak_before > 2000, "expected audible tone in parecord output, peak={peak_before}");

    // Restart the daemon mid-recording: `yori mic` keeps the PulseAudio stream alive.
    drop(att);
    drop(client);
    studio.restarts_onto_a_new_build().await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    bob.attach(&dev).await?;
    bob.types(&dev, "kill -0 $(pgrep -f 'parecord.*captured.raw' | head -n1) && echo still_recording\r").await?;
    bob.sees(&dev, "still_recording").await?;

    // Reconnect and stream again through the surviving PulseAudio recording.
    let client2 = Client::connect(studio.home()).await?;
    let (tid2, mic_ready2) = wait_terminal(&client2, "dev", 1).await?;
    anyhow::ensure!(mic_ready2, "adopted Linux terminal keeps mic_ready=true");
    let mut att2 = attach_term(&client2, &tid2).await?;
    wait_event(&mut att2, Duration::from_secs(3), |e| matches!(e, Event::Driver(_))).await?;
    let session2 = att2.mic_start().await?;
    stream_tone(&session2, 1, 20).await?;
    tokio::time::sleep(Duration::from_millis(150)).await;
    bob.types(&dev, "pkill -f 'parecord.*captured.raw'; echo stopped_rec\r").await?;
    bob.sees(&dev, "stopped_rec").await?;
    let (bytes_after, _) = pcm_s16le_peak(&out)?;
    anyhow::ensure!(
        bytes_after > bytes_before,
        "expected recording to grow across restart ({bytes_before} -> {bytes_after})"
    );
    Ok(())
}

/// Shared session microphone authority, cross-terminal `SO_PEERCRED` isolation,
/// immediate control-handover cutoff, live-mic presence, and coalesced history metadata.
#[scenario(id = "S-223", tags = ["network", "protocol"])]
async fn mic_authority_isolation_and_history_in_a_shared_session(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    let t1 = bob.start(&studio, "pair", Program::Shell).await?;
    let t2 = bob.starts_another(&t1, Program::Shell).await?;
    bob.attach(&t1).await?;
    bob.attach(&t2).await?;

    // Cross-terminal SO_PEERCRED + token check refuses another terminal's parecord.
    bob.types(&t1, "printf '%s' \"$PULSE_SERVER\" > \"$HOME/t1.pulse\" && echo saved_sock\r").await?;
    bob.sees(&t1, "saved_sock").await?;
    bob.types(&t2, "PULSE_SERVER=$(cat \"$HOME/t1.pulse\") parecord --raw /dev/null; echo cross_exit=$?\r").await?;
    bob.sees(&t2, "cross_exit=1").await?;

    // Invite Editor Kai and Viewer Mia from separate machines (CLI join records studio in their homes).
    let desk = w.machine("desk").await?;
    let inv_ed = bob.invites(&t1, Role::Editor).await?;
    let _kai = w.person("kai").cli().on(&desk).joins_with(&inv_ed, &t1).await?;

    let tablet = w.machine("tablet").await?;
    let inv_vw = bob.invites(&t1, Role::Viewer).await?;
    let _mia = w.person("mia").cli().on(&tablet).joins_with(&inv_vw, &t1).await?;

    // Viewer is refused mic_start.
    let mia_client = Client::connect_to(tablet.home(), "studio").await?;
    let (tid, _) = wait_terminal(&mia_client, "pair", 1).await?;
    let mia_att = attach_term(&mia_client, &tid).await?;
    anyhow::ensure!(mia_att.mic_start().await.is_err(), "viewer must be refused mic_start");

    // Editor Kai connects, gets control handed by Bob, and starts mic.
    let kai_client = Client::connect_to(desk.home(), "studio").await?;
    let (tid_k, _) = wait_terminal(&kai_client, "pair", 1).await?;
    let mut kai_att = attach_term(&kai_client, &tid_k).await?;
    let bob_client = Client::connect(studio.home()).await?;
    let (tid_b, _) = wait_terminal(&bob_client, "pair", 1).await?;
    let mut bob_att = attach_term(&bob_client, &tid_b).await?;

    // Wait for Kai's attachment to appear in watchers, then Bob hands control to Kai.
    let ev = wait_event(
        &mut bob_att,
        Duration::from_secs(3),
        |e| matches!(e, Event::Watchers(ws) if ws.iter().any(|m| m.name == "kai")),
    )
    .await?;
    let Event::Watchers(ws) = ev else { unreachable!() };
    let kai_id = ws.iter().find(|m| m.name == "kai").unwrap().id;
    bob_att.give(kai_id)?;
    wait_event(&mut kai_att, Duration::from_secs(3), |e| matches!(e, Event::Driver(Some(m)) if m.is_you)).await?;

    let kai_session = kai_att.mic_start().await?;
    anyhow::ensure!(kai_session.shared_machine_editors(), "shared_machine_editors must be true");
    wait_event(&mut bob_att, Duration::from_secs(3), |e| matches!(e, Event::MicBy(Some(m)) if m.name == "kai")).await?;

    // Owner Bob cannot silently steal driving by calling mic_start while Kai drives.
    anyhow::ensure!(bob_att.mic_start().await.is_err(), "owner must not silently steal driving via mic_start");

    // Explicit control takeover immediately revokes Kai's mic stream.
    bob_att.take()?;
    expect_mic_stopped(&mut kai_att, MicStopReason::ControlMoved).await?;
    wait_event(&mut bob_att, Duration::from_secs(3), |e| matches!(e, Event::Driver(Some(m)) if m.is_you)).await?;

    // Bob starts mic twice within 30 s; history records coalesced metadata only.
    let _b1 = bob_att.mic_start().await?;
    bob_att.mic_stop()?;
    let _b2 = bob_att.mic_start().await?;
    bob_att.mic_stop()?;
    let hist = bob_client.session_history(&SessionId::new("pair"), None, 50).await?;
    let mic_entries: Vec<_> =
        hist.entries.iter().filter(|e| matches!(e.what, yori_client::Happened::MicUsed { .. })).collect();
    anyhow::ensure!(
        mic_entries.len() == 2,
        "expected 2 coalesced MicUsed entries (1 Kai + 1 coalesced Bob), got {}",
        mic_entries.len()
    );
    Ok(())
}

/// Dedicated `yori-mic/1` QUIC datagrams keep keystroke echo prompt on a shaped
/// 20 Mbit/s 60 ms link and stream cleanly through a relay.
#[scenario(id = "S-224", tags = ["network", "protocol"])]
async fn mic_over_shaped_and_relayed_links_keeps_typing_prompt(w: &mut World) -> Result<()> {
    let book = w.machine("book").await?;
    let bench = w.machine("bench").await?;
    let carol = w.person("carol").cli().owner_on(&bench).await?;
    let dee = w.person("dee").cli().owner_on(&book).await?;
    carol.opens_a_pairing_window().await?;
    dee.pairs_with_nearby(&bench).await?;
    both_say_the_codes_match(&dee, &carol).await?;
    dee.is_told_it_paired_with("bench").await?;

    let link = w.net().between(&book, &bench)?;
    link.rate(HOTEL_WIFI)?.latency(HOTEL_LATENCY)?;
    let typing = w.person("dee").on(&book).connects_to(&bench).await?;
    let notes = typing.start(&bench, "notes", Program::Shell).await?;
    typing.attach(&notes).await?;
    typing.drives(&notes).await?;
    let alone = typing.times_their_typing(&notes, "alone", &link, &bench).await?;

    // Stream Opus CBR over yori-mic/1 QUIC datagrams beside interactive typing.
    let remote = Client::connect_to(book.home(), "bench").await?;
    let (tid, _) = wait_terminal(&remote, "notes", 1).await?;
    let mut att = attach_term(&remote, &tid).await?;
    wait_event(&mut att, Duration::from_secs(3), |e| matches!(e, Event::Driver(_))).await?;
    let mic = att.mic_start().await?;
    let streaming = tokio::spawn(async move {
        let _ = stream_tone(&mic, 1, 600).await;
    });
    let beside = typing.times_their_typing(&notes, "beside", &link, &bench).await?;
    streaming.abort();
    att.mic_stop()?;
    typing.sees_their_keys_echo_as_promptly(&alone, &beside)?;

    // Also prove audio flows over a relayed path.
    let relay = w.relay().await?;
    let studio = w.machine("studio").await?;
    let (laptop_r, _bob_r, _alice_r) = paired_through_the_relay(w, &relay, &studio).await?;
    let remote_r = Client::connect_to(laptop_r.home(), "studio").await?;
    let started = remote_r.start(start_shell(None)).await?;
    let mut att_r = attach_term(&remote_r, &started.terminal).await?;
    wait_event(&mut att_r, Duration::from_secs(3), |e| matches!(e, Event::Driver(_))).await?;
    let out = studio.home().join("relayed.raw");
    let cmd = format!("parecord --raw --format=s16le --rate=16000 --channels=1 {} & echo rel_pid=$!\r", out.display());
    att_r.input(cmd)?;
    wait_event(&mut att_r, Duration::from_secs(5), |e| matches!(e, Event::MicRecording(true))).await?;
    let before = relay.passed().await;
    let mic_r = att_r.mic_start().await?;
    stream_tone(&mic_r, 1, 25).await?;
    tokio::time::sleep(Duration::from_millis(120)).await;
    relay.passes_again_since(before).await?;
    let (_, peak) = pcm_s16le_peak(&out)?;
    anyhow::ensure!(peak > 2000, "expected audible relayed tone, peak={peak}");
    Ok(())
}

/// Fast focus-switch between terminals reuses one warm `yori-mic/1` connection,
/// multi-window same-person takeover sends `TakenOver`, and channel close clears presence.
#[scenario(id = "S-225", tags = ["network", "protocol"])]
async fn mic_switches_cleanly_between_terminals_and_windows(w: &mut World) -> Result<()> {
    let laptop = w.machine("laptop").await?;
    let studio = w.machine("studio").await?;
    w.pairs(&laptop, &studio).await?;

    let win1 = Client::connect_to(laptop.home(), "studio").await?;
    let t1 = win1.start(start_shell(None)).await?;
    let t2 = win1.start(start_shell(Some(t1.session.clone()))).await?;
    let mut att1 = attach_term(&win1, &t1.terminal).await?;
    let mut att2 = attach_term(&win1, &t2.terminal).await?;
    wait_event(&mut att1, Duration::from_secs(3), |e| matches!(e, Event::Driver(_))).await?;
    wait_event(&mut att2, Duration::from_secs(3), |e| matches!(e, Event::Driver(_))).await?;

    // Stream on t1, then switch to t2 on the same warm yori-mic/1 connection.
    let s1 = att1.mic_start().await?;
    stream_tone(&s1, 1, 5).await?;
    att1.mic_stop()?;
    let s2 = att2.mic_start().await?;
    stream_tone(&s2, 1, 5).await?;

    // Second window of the same owner takes over t2's mic cleanly (D26).
    let win2 = Client::connect_to(laptop.home(), "studio").await?;
    let mut att2_w2 = attach_term(&win2, &t2.terminal).await?;
    wait_event(&mut att2_w2, Duration::from_secs(3), |e| matches!(e, Event::Driver(_))).await?;
    let s2_w2 = att2_w2.mic_start().await?;
    expect_mic_stopped(&mut att2, MicStopReason::TakenOver).await?;
    stream_tone(&s2_w2, 1, 5).await?;

    // Closing win2's attachment clears live-mic presence on t2.
    drop(att2_w2);
    wait_event(&mut att2, Duration::from_secs(3), |e| matches!(e, Event::MicBy(None))).await?;
    win1.close_mic_transport().await;
    win2.close_mic_transport().await;
    Ok(())
}
