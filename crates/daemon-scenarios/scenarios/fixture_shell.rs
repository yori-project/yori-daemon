use anyhow::{Context as _, Result, ensure};
use std::path::PathBuf;
use yori_scenario::{PROCESS_TIMEOUT, World};

pub(super) async fn compile(world: &World) -> Result<PathBuf> {
    let name = world.root().file_name().context("the run has no scratch directory name")?;
    let directory = crate::builds::workspace().join("target/scenario-shell-fixtures").join(name);
    std::fs::create_dir_all(&directory)?;
    let executable = directory.join("bash");
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios/fixture_shell/stand_in.rs");
    let mut compiler = tokio::process::Command::new("clippy-driver");
    compiler.args(["--edition=2024", "--deny=warnings", "--crate-name=scenario_fixture_shell"]);
    compiler.arg(source).arg("-o").arg(&executable).kill_on_drop(true);
    let output = tokio::time::timeout(PROCESS_TIMEOUT, compiler.output()).await??;
    ensure!(output.status.success(), "fixture shell compilation failed: {}", String::from_utf8_lossy(&output.stderr));
    Ok(executable)
}

pub(super) fn check_captured(machine: &yori_scenario::Machine) -> Result<()> {
    let marker = machine.home().join("work/fixture-login-captured");
    ensure!(std::fs::read(marker)? == b"captured", "checked launch did not execute the fixture login adapter");
    Ok(())
}
