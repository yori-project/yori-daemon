use super::*;
use crate::machine::Settings;

#[test]
fn fixture_shell_defaults_and_explicit_selection_are_literal() {
    let settings = Settings::default();
    assert_eq!(settings.shell(), Path::new("/bin/sh"));
    validate(settings.shell()).unwrap();
    let explicit = Settings { shell: Some(std::env::current_exe().unwrap()), ..settings };
    assert_eq!(explicit.shell(), std::env::current_exe().unwrap());
    validate(explicit.shell()).unwrap();
}

#[test]
fn invalid_fixture_shells_are_refused_instead_of_falling_back() {
    for shell in ["relative", "/no/such/fixture-shell", "/dev/null", "/"] {
        assert!(validate(Path::new(shell)).is_err(), "{shell}");
    }
    let scratch = crate::scratch::TestScratch::new();
    let file = scratch.root().join("not-executable");
    std::fs::write(&file, b"fixture data").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(validate(&file).is_err());
}

#[tokio::test]
async fn selected_shell_survives_planned_and_crash_restart_and_beats_command_overrides() {
    crate::end_hooks::as_the_cores_tests();
    let selected = compile_marker_shell().await;
    for restart in [Restart::None, Restart::Planned, Restart::Crash] {
        let mut world = crate::World::new("fixture shell restart selection").unwrap();
        let machine = world.machine("studio").shell(&selected).await.unwrap();
        let command = machine
            .starting_a_daemon(&crate::paths::yori_binary().await.unwrap(), &[("SHELL", "/not-selected")])
            .unwrap();
        assert_selected(&command, &selected);
        let command = machine.yori_command(&selected, &[], vec![("SHELL".into(), "/not-selected".into())]);
        assert_selected(&command, &selected);
        match restart {
            Restart::None => {}
            Restart::Planned => machine.restarts_onto_a_new_build().await.unwrap(),
            Restart::Crash => {
                machine.daemon_crashes().await.unwrap();
                machine.daemon_starts_again().await.unwrap();
            }
        }
        assert!(machine.holder_pids().is_empty());
        let marker = machine.home().join("fixture-shell-selected");
        assert!(!marker.exists());
        let person = world.person("alice").owner_on(&machine).await.unwrap();
        person.start(&machine, "probe", crate::Program::Default).await.unwrap();
        crate::poll(crate::CHECK_TIMEOUT, || async {
            let observed = std::fs::read(&marker)?;
            anyhow::ensure!(observed == selected.as_os_str().as_bytes(), "wrong inherited shell");
            anyhow::Ok(())
        })
        .await
        .unwrap();
        world.finish().await.unwrap();
    }
}

enum Restart {
    None,
    Planned,
    Crash,
}

fn assert_selected(command: &tokio::process::Command, selected: &Path) {
    assert_eq!(command.as_std().get_envs().find(|(key, _)| *key == "SHELL").unwrap().1, Some(selected.as_os_str()));
}

async fn compile_marker_shell() -> std::path::PathBuf {
    let directory = crate::paths::target_dir().join("scenario-shell-tests").join(std::process::id().to_string());
    std::fs::create_dir_all(&directory).unwrap();
    let executable = directory.join("marker-shell");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/machine/shell/tests/marker_shell.rs");
    let mut compiler = tokio::process::Command::new("clippy-driver");
    compiler.args(["--edition=2024", "--deny=warnings", "--crate-name=scenario_marker_shell"]);
    compiler.arg(source).arg("-o").arg(&executable).kill_on_drop(true);
    let output = tokio::time::timeout(crate::PROCESS_TIMEOUT, compiler.output()).await.unwrap().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    executable
}
