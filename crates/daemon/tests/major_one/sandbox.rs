//! Who may watch or manage a machine's sandbox, config persistence, mount
//! validation, and Phase 1 local-only enforcement.

use super::*;
use yori_proto::Refusal;
use yori_proto::sandbox::{Ask, Config as SandboxConfig, NetworkMode, OperationKind, Reply};

const SANDBOX: [&str; 2] = [capability::SESSIONS, capability::SANDBOX];

async fn ask(who: &mut One, ask: Ask) -> ServerMsg {
    who.ask(|id| ClientMsg::Sandbox { id, ask }).await
}

#[tokio::test]
async fn only_a_local_owner_with_sandbox_capability_may_manage_sandbox() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;

    // Non-owners (Editor/Viewer) are refused even on the local socket.
    for role in [Role::Editor, Role::Viewer] {
        let let_in = LetIn::Granted(Grant::sessions([(1, role)]));
        let mut member = One::let_in_listing(&daemon, let_in, 1 << 20, &SANDBOX).await;
        for asked in
            [Ask::Watch, Ask::Action { kind: OperationKind::Start, expected_generation: None, all_generations: false }]
        {
            let told = ask(&mut member, asked.clone()).await;
            assert!(matches!(told, ServerMsg::Refused { refusal: Refusal::NotAllowed, .. }), "{role:?}: {told:?}");
        }
    }

    // A local owner who did not advertise `sandbox` capability is refused.
    let mut without_cap =
        One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &[capability::SESSIONS]).await;
    let told = ask(&mut without_cap, Ask::Watch).await;
    assert!(matches!(told, ServerMsg::Refused { refusal: Refusal::NotAllowed, .. }), "{told:?}");

    // A remote network owner is refused in Phase 1 (local-only gate).
    let laptop = DeviceKey::generate().unwrap().public();
    let mut local = One::owner(&daemon).await;
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() };
    assert!(matches!(local.ask(add).await, ServerMsg::Trusted { .. }));
    let mut remote =
        One::let_in_listing(&daemon, LetIn::Admitted(daemon.admit(&laptop).unwrap()), 1 << 20, &SANDBOX).await;
    for asked in
        [Ask::Watch, Ask::Action { kind: OperationKind::Start, expected_generation: None, all_generations: false }]
    {
        let told = ask(&mut remote, asked.clone()).await;
        assert!(matches!(told, ServerMsg::Refused { refusal: Refusal::NotAllowed, .. }), "remote {asked:?}: {told:?}");
    }
}

#[tokio::test]
async fn watch_save_config_and_mounts_round_trip_and_push_updates() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let project = Scratch::new();
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let mut watcher = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;

    let ServerMsg::Sandbox { reply: Reply::State(initial), .. } = ask(&mut watcher, Ask::Watch).await else {
        panic!("expected initial sandbox state");
    };
    assert_eq!(initial.config.cpus, 4);
    assert!(initial.config.mounts.is_empty());

    let next_cfg = SandboxConfig {
        enabled: true,
        name: "Dev Sandbox".into(),
        network: NetworkMode::Offline,
        resource_mode: yori_proto::sandbox::ResourceMode::Manual,
        cpus: 6,
        memory_mib: 6144,
        disk_gib: 48,
        rosetta: false,
        mounts: Vec::new(),
    };
    let ServerMsg::Sandbox { reply: Reply::State(saved), .. } = ask(&mut owner, Ask::SaveConfig(next_cfg)).await else {
        panic!("expected saved sandbox state");
    };
    assert_eq!(saved.config.name, "Dev Sandbox");
    assert_eq!(saved.config.network, NetworkMode::Offline);
    assert_eq!(saved.config.cpus, 6);

    // Watcher receives the pushed snapshot on id = 0.
    watcher
        .until_on(
            0,
            |msg| matches!(msg, ServerMsg::Sandbox { id: 0, reply: Reply::State(s) } if s.config.name == "Dev Sandbox"),
        )
        .await;

    // Adding a valid project mount succeeds; mounting `/` is rejected.
    let bad = ask(&mut owner, Ask::AddMount { host_path: "/".into(), expected_generation: None }).await;
    assert!(matches!(bad, ServerMsg::Error { .. }), "expected mount rejection: {bad:?}");

    let ServerMsg::Sandbox { reply: Reply::State(mounted), .. } =
        ask(&mut owner, Ask::AddMount { host_path: project.0.display().to_string(), expected_generation: None }).await
    else {
        panic!("expected mounted state");
    };
    assert_eq!(mounted.config.mounts.len(), 1);
    let guest_name = mounted.config.mounts[0].guest_name.clone();

    let ServerMsg::Sandbox { reply: Reply::State(unmounted), .. } =
        ask(&mut owner, Ask::RemoveMount { guest_name, expected_host_path: None }).await
    else {
        panic!("expected unmounted state");
    };
    assert!(unmounted.config.mounts.is_empty());
}

#[tokio::test]
async fn concurrent_add_mounts_serialize_without_losing_updates() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let projects: Vec<Scratch> = (0..8).map(|_| Scratch::new()).collect();
    let mut handles = Vec::new();
    for project in &projects {
        let daemon = daemon.clone();
        let path = project.0.display().to_string();
        handles.push(tokio::spawn(async move {
            let mut client = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
            ask(&mut client, Ask::AddMount { host_path: path, expected_generation: None }).await
        }));
    }
    for handle in handles {
        let reply = handle.await.unwrap();
        assert!(matches!(reply, ServerMsg::Sandbox { reply: Reply::State(_), .. }), "unexpected reply: {reply:?}");
    }
    let mut check = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let ServerMsg::Sandbox { reply: Reply::State(final_state), .. } = ask(&mut check, Ask::Watch).await else {
        panic!("expected sandbox state");
    };
    assert_eq!(final_state.config.mounts.len(), projects.len(), "every concurrent AddMount must persist");
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
#[tokio::test]
async fn reset_is_refused_on_unsupported_host_without_deleting_disk() {
    let home = Scratch::new();
    let legacy_dir = home.0.join("sandbox/instances/default/gen-1");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    let disk = legacy_dir.join("disk.img");
    std::fs::write(&disk, b"keep-me").unwrap();
    std::fs::write(
        home.0.join("sandbox/instances/default/active.json"),
        r#"{"schema":1,"format":"legacy-direct-boot","next_generation":2,"active_generation":1}"#,
    )
    .unwrap();

    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let reply = ask(
        &mut owner,
        Ask::Action { kind: OperationKind::ResetDisk, expected_generation: None, all_generations: false },
    )
    .await;
    assert!(
        matches!(reply, ServerMsg::Error { .. }),
        "unsupported ResetDisk must be refused before reservation: {reply:?}"
    );
    assert!(disk.is_file(), "unsupported host must never delete disk.img on ResetDisk");
    let active = yori_sandbox::ActiveState::load(&home.0.join("sandbox/instances/default/active.json"))
        .unwrap()
        .expect("active.json must remain intact");
    assert_eq!(active.active_generation, Some(1));
    assert!(active.intent.is_none(), "unsupported reset must NOT persist Resetting intent");
    let ServerMsg::Sandbox { reply: Reply::State(st), .. } = ask(&mut owner, Ask::Watch).await else {
        panic!("expected sandbox state");
    };
    assert_eq!(
        st.phase,
        yori_proto::sandbox::Phase::Unsupported,
        "status must stay unsupported, not recovery_required"
    );
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
#[tokio::test]
async fn unsupported_recovery_reset_does_not_schedule_resetting_intent() {
    let home = Scratch::new();
    let gen1 = home.0.join("sandbox/instances/default/gen-1");
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"keep-me").unwrap();
    let active_json = home.0.join("sandbox/instances/default/active.json");
    assert!(!active_json.exists());

    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let reply = ask(
        &mut owner,
        Ask::Action { kind: OperationKind::ResetDisk, expected_generation: None, all_generations: false },
    )
    .await;
    assert!(matches!(reply, ServerMsg::Error { .. }), "expected refusal on unsupported host: {reply:?}");
    assert!(!active_json.exists(), "must not persist Resetting intent on unsupported host");
    assert!(gen1.join("disk.img").is_file());
}

#[tokio::test]
async fn concurrent_patch_configs_preserve_both_updates() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let d1 = daemon.clone();
    let d2 = daemon.clone();
    let t1 = tokio::spawn(async move {
        let mut c = One::let_in_listing(&d1, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
        ask(
            &mut c,
            Ask::PatchConfig(yori_proto::sandbox::ConfigPatch {
                network: Some(NetworkMode::Offline),
                ..Default::default()
            }),
        )
        .await
    });
    let t2 = tokio::spawn(async move {
        let mut c = One::let_in_listing(&d2, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
        ask(
            &mut c,
            Ask::PatchConfig(yori_proto::sandbox::ConfigPatch {
                resource_mode: Some(yori_proto::sandbox::ResourceMode::Manual),
                cpus: Some(3),
                ..Default::default()
            }),
        )
        .await
    });
    let (r1, r2) = tokio::join!(t1, t2);
    assert!(matches!(r1.unwrap(), ServerMsg::Sandbox { reply: Reply::State(_), .. }));
    assert!(matches!(r2.unwrap(), ServerMsg::Sandbox { reply: Reply::State(_), .. }));

    let mut check = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let ServerMsg::Sandbox { reply: Reply::State(final_state), .. } = ask(&mut check, Ask::Watch).await else {
        panic!("expected sandbox state");
    };
    assert_eq!(final_state.config.network, NetworkMode::Offline);
    assert_eq!(final_state.config.resource_mode, yori_proto::sandbox::ResourceMode::Manual);
    assert_eq!(final_state.config.cpus, 3);
    assert!(final_state.state_rev >= 2);
}

#[tokio::test]
async fn patch_config_reloads_manual_toml_edits_and_remove_mount_works_with_inaccessible_siblings() {
    let home = Scratch::new();
    let p1 = Scratch::new();
    let p2 = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;

    // Add two mounts, then delete BOTH directories from disk.
    let ServerMsg::Sandbox { reply: Reply::State(m1), .. } =
        ask(&mut owner, Ask::AddMount { host_path: p1.0.display().to_string(), expected_generation: None }).await
    else {
        panic!("expected mount 1");
    };
    let name1 = m1.config.mounts[0].guest_name.clone();
    let ServerMsg::Sandbox { reply: Reply::State(m2), .. } =
        ask(&mut owner, Ask::AddMount { host_path: p2.0.display().to_string(), expected_generation: None }).await
    else {
        panic!("expected mount 2");
    };
    let name2 = m2.config.mounts[1].guest_name.clone();
    drop(p1);
    drop(p2);

    // Removing the first stale mount must succeed even while the second is inaccessible.
    let ServerMsg::Sandbox { reply: Reply::State(after1), .. } =
        ask(&mut owner, Ask::RemoveMount { guest_name: name1, expected_host_path: None }).await
    else {
        panic!("expected first stale mount removal to succeed");
    };
    assert_eq!(after1.config.mounts.len(), 1);
    let ServerMsg::Sandbox { reply: Reply::State(after2), .. } =
        ask(&mut owner, Ask::RemoveMount { guest_name: name2, expected_host_path: None }).await
    else {
        panic!("expected second stale mount removal to succeed");
    };
    assert!(after2.config.mounts.is_empty());

    // Manually edit config.toml to offline, then patch cpus: offline must be preserved.
    let cfg_path = home.0.join("sandbox/config.toml");
    let text = std::fs::read_to_string(&cfg_path).unwrap().replace("network = \"internet\"", "network = \"offline\"");
    std::fs::write(&cfg_path, text).unwrap();
    let ServerMsg::Sandbox { reply: Reply::State(patched), .. } = ask(
        &mut owner,
        Ask::PatchConfig(yori_proto::sandbox::ConfigPatch {
            resource_mode: Some(yori_proto::sandbox::ResourceMode::Manual),
            cpus: Some(2),
            ..Default::default()
        }),
    )
    .await
    else {
        panic!("expected patched state");
    };
    assert_eq!(patched.config.network, NetworkMode::Offline);
    assert_eq!(patched.config.cpus, 2);
}

#[tokio::test]
async fn reset_disk_with_stale_expected_generation_is_rejected() {
    let home = Scratch::new();
    let gen2 = home.0.join("sandbox/instances/default/gen-2");
    std::fs::create_dir_all(&gen2).unwrap();
    std::fs::write(gen2.join("disk.img"), b"gen2-disk").unwrap();
    std::fs::write(
        home.0.join("sandbox/instances/default/active.json"),
        r#"{"schema":1,"format":"legacy-direct-boot","next_generation":3,"active_generation":2}"#,
    )
    .unwrap();

    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let reply = ask(
        &mut owner,
        Ask::Action { kind: OperationKind::ResetDisk, expected_generation: Some(1), all_generations: false },
    )
    .await;
    assert!(
        matches!(reply, ServerMsg::Error { ref message, .. } if message.contains("generation changed")),
        "expected stale generation refusal, got {reply:?}"
    );
    assert!(gen2.join("disk.img").is_file(), "gen-2 disk must remain untouched");
}

#[tokio::test]
async fn reset_disk_preserves_existing_active_json_when_legacy_dir_is_foreign() {
    let home = Scratch::new();
    let foreign = Scratch::new();
    let inst_root = home.0.join("sandbox/instances/default");
    std::fs::create_dir_all(&inst_root).unwrap();
    let active_json = inst_root.join("active.json");
    let raw = serde_json::json!({
        "schema": 1,
        "format": "legacy-direct-boot",
        "next_generation": 4,
        "active_generation": 3,
        "legacy_dir": foreign.0,
    })
    .to_string();
    std::fs::write(&active_json, &raw).unwrap();

    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let reply = ask(
        &mut owner,
        Ask::Action { kind: OperationKind::ResetDisk, expected_generation: None, all_generations: false },
    )
    .await;
    assert!(matches!(reply, ServerMsg::Error { .. }), "foreign legacy_dir must refuse reset: {reply:?}");
    assert_eq!(std::fs::read_to_string(&active_json).unwrap(), raw, "active.json must not be overwritten");
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
#[tokio::test]
async fn unsupported_restart_fails_without_clearing_enabled_config() {
    let home = Scratch::new();
    let cfg_path = home.0.join("sandbox/config.toml");
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(&cfg_path, "enabled = true\nnetwork = \"offline\"\n").unwrap();

    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let mut watcher = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let ServerMsg::Sandbox { reply: Reply::State(_), .. } = ask(&mut watcher, Ask::Watch).await else {
        panic!("expected initial watch state");
    };
    let ServerMsg::Sandbox { reply: Reply::Accepted { operation_id }, .. } = ask(
        &mut owner,
        Ask::Action { kind: OperationKind::Restart, expected_generation: None, all_generations: false },
    )
    .await
    else {
        panic!("expected accepted restart operation");
    };
    watcher
        .until_on(0, |msg| {
            matches!(
                msg,
                ServerMsg::Sandbox { id: 0, reply: Reply::State(s) }
                if s.last_operation.as_ref().is_some_and(|o| o.id == operation_id && !o.ok)
            )
        })
        .await;
    let text = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(text.contains("enabled = true"), "unsupported restart must not mutate enabled=true: {text}");
}

#[tokio::test]
async fn add_mount_validates_expected_generation() {
    let home = Scratch::new();
    let proj = Scratch::new();
    let gen1 = home.0.join("sandbox/instances/default/gen-1");
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"disk").unwrap();
    std::fs::write(
        home.0.join("sandbox/instances/default/active.json"),
        r#"{"schema":1,"format":"legacy-direct-boot","next_generation":2,"active_generation":1}"#,
    )
    .unwrap();
    std::fs::create_dir_all(home.0.join("sandbox")).unwrap();
    std::fs::write(home.0.join("sandbox/config.toml"), "network = \"offline\"\n").unwrap();

    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let stale =
        ask(&mut owner, Ask::AddMount { host_path: proj.0.display().to_string(), expected_generation: Some(2) }).await;
    assert!(
        matches!(stale, ServerMsg::Error { ref message, .. } if message.contains("generation changed")),
        "expected stale generation error, got {stale:?}"
    );
    let ok =
        ask(&mut owner, Ask::AddMount { host_path: proj.0.display().to_string(), expected_generation: Some(1) }).await;
    assert!(matches!(ok, ServerMsg::Sandbox { reply: Reply::State(ref s), .. } if s.config.mounts.len() == 1));

    // Once a Resetting intent is recorded for generation 1, mounting for generation 1 must be refused.
    std::fs::write(
        home.0.join("sandbox/instances/default/active.json"),
        r#"{"schema":1,"format":"legacy-direct-boot","next_generation":2,"active_generation":1,"intent":{"kind":"resetting","generation":1,"public_key":null}}"#,
    )
    .unwrap();
    let proj2 = Scratch::new();
    for expected in [Some(1), None] {
        let during_reset =
            ask(&mut owner, Ask::AddMount { host_path: proj2.0.display().to_string(), expected_generation: expected })
                .await;
        assert!(
            matches!(during_reset, ServerMsg::Error { ref message, .. } if message.contains("reset is in progress")),
            "expected reset-in-progress error for expected_generation={expected:?}, got {during_reset:?}"
        );
    }
    let mut save_add = match ok {
        ServerMsg::Sandbox { reply: Reply::State(s), .. } => s.config,
        other => panic!("expected state reply, got {other:?}"),
    };
    save_add
        .mounts
        .push(yori_proto::sandbox::Mount { host_path: proj2.0.display().to_string(), guest_name: "proj2".into() });
    let save_err = ask(&mut owner, Ask::SaveConfig(save_add.clone())).await;
    assert!(
        matches!(save_err, ServerMsg::Error { ref message, .. } if message.contains("reset is in progress")),
        "SaveConfig adding a mount during Resetting must be refused, got {save_err:?}"
    );
    save_add.mounts.clear();
    let save_rm = ask(&mut owner, Ask::SaveConfig(save_add)).await;
    assert!(
        matches!(save_rm, ServerMsg::Sandbox { reply: Reply::State(ref s), .. } if s.config.mounts.is_empty()),
        "SaveConfig removing mounts during Resetting must remain allowed, got {save_rm:?}"
    );
}

#[tokio::test]
async fn unwatch_stops_pushed_sandbox_state_updates_without_closing_connection() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut owner = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    let mut watcher = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SANDBOX).await;
    assert!(matches!(ask(&mut watcher, Ask::Watch).await, ServerMsg::Sandbox { reply: Reply::State(_), .. }));
    assert!(matches!(ask(&mut watcher, Ask::Unwatch).await, ServerMsg::Sandbox { reply: Reply::Unwatched, .. }));
    let patch = yori_proto::sandbox::ConfigPatch { name: Some("After Unwatch".into()), ..Default::default() };
    assert!(matches!(
        ask(&mut owner, Ask::PatchConfig(patch)).await,
        ServerMsg::Sandbox { reply: Reply::State(_), .. }
    ));
    // Watcher remains connected and can re-subscribe, receiving the updated name only on demand.
    let rewatched = ask(&mut watcher, Ask::Watch).await;
    assert!(matches!(
        rewatched,
        ServerMsg::Sandbox { reply: Reply::State(ref s), .. } if s.config.name == "After Unwatch"
    ));
}
