use crate::prelude::*;
use anyhow::{Context as _, ensure};
use std::path::PathBuf;
use yori_client::agent_handover::HandoverCommand;
use yori_scenario::PROCESS_TIMEOUT;

const MARK: u8 = 4;

pub(super) struct Fixture {
    pub(super) folder: PathBuf,
    executable: PathBuf,
    receipt: PathBuf,
}

impl Fixture {
    pub(super) async fn install(machine: &Machine) -> Result<Self> {
        let folder = machine.home().join("work");
        std::fs::create_dir(&folder)?;
        std::fs::create_dir(folder.join("other"))?;
        let run = machine.home().parent().and_then(std::path::Path::file_name).context("missing scenario run")?;
        let build = crate::builds::workspace().join("target/scenario-handover-fixtures").join(run);
        std::fs::create_dir_all(&build)?;
        let executable = build.join("neutral-handover-agent");
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios/agent_handover/stand_in.rs");
        let mut compiler = tokio::process::Command::new("clippy-driver");
        compiler.args(["--edition=2024", "--deny=warnings", "--crate-name=handover_stand_in"]);
        compiler.arg(source).arg("-o").arg(&executable).kill_on_drop(true);
        let output = tokio::time::timeout(PROCESS_TIMEOUT, compiler.output()).await??;
        ensure!(output.status.success(), "fixture compilation failed: {}", String::from_utf8_lossy(&output.stderr));
        Ok(Self { folder: folder.canonicalize()?, executable, receipt: machine.home().join("handover-receipt") })
    }

    pub(super) fn command(&self) -> HandoverCommand {
        HandoverCommand {
            executable: self.executable.clone(),
            arguments: vec![self.receipt.to_string_lossy().into_owned()],
        }
    }

    pub(super) async fn barrier(&self, person: &Person, target: &Terminal, mut expected: Vec<u8>) -> Result<Vec<u8>> {
        expected.push(MARK);
        person.types(target, "\x04").await?;
        person.sees(target, &format!("received {} bytes", expected.len())).await?;
        let actual = std::fs::read(&self.receipt).context("stand-in did not record PTY input")?;
        ensure!(actual == expected, "PTY input differs: expected {} bytes, received {}", expected.len(), actual.len());
        Ok(expected)
    }

    pub(super) fn check_metadata(&self, machine: &Machine, brief: &str) -> Result<()> {
        let checks = std::fs::read_to_string(self.receipt.with_extension("metadata"))?;
        ensure!(
            checks == "brief_seen=true\nbrief_in_arguments=false\nbrief_in_environment=false\n",
            "fixture detected brief in launch arguments or environment"
        );
        let mut paths = vec![
            yori_daemon::state::sessions_file(machine.home()),
            yori_daemon::state::terminals_file(machine.home()),
            self.receipt.with_extension("metadata"),
        ];
        for directory in [machine.home().to_path_buf(), yori_daemon::holder::dir(machine.home())] {
            paths.extend(logs(&directory)?);
        }
        for path in paths {
            let bytes = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
            ensure!(!bytes.windows(brief.len()).any(|window| window == brief.as_bytes()), "brief leaked into metadata");
        }
        Ok(())
    }
}

fn logs(directory: &std::path::Path) -> Result<Vec<PathBuf>> {
    let entries = std::fs::read_dir(directory)?.collect::<std::io::Result<Vec<_>>>()?;
    Ok(entries
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "log"))
        .collect())
}
