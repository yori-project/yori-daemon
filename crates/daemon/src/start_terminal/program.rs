use super::{ProgramRun, Spawned, StartProgram, shown};
use crate::grant::RecordedStarter;
use crate::link::{self, Link};
use crate::starts_in_flight::StartInFlight;
use crate::terminal::{Place, new_screen};
use crate::{Daemon, holder};
use anyhow::{Context as _, Result, bail, ensure};
use std::sync::Arc;
use yori_proto::{Person, holder::ToHolder};

pub(super) struct Launch<'a> {
    pub(super) starter: RecordedStarter,
    pub(super) by: Option<&'a Person>,
    pub(super) program: StartProgram,
}

impl Daemon {
    pub(super) async fn spawn_program(&self, place: &Place, launch: Launch<'_>) -> Result<Spawned> {
        let screen = new_screen(launch.program.cols, launch.program.rows)?;
        let token = self.token_key.new_token()?;
        let shown = shown(&launch.program.command);
        let mut environment =
            crate::shell_integration::env_for_spawn(&self.config.home, &launch.program.command, launch.by).await;
        environment.extend(crate::programs_folder::environment(self.config.home.as_deref()));
        if let Some(exclusion) = &launch.program.chat_exclusion {
            environment.push(exclusion.environment());
        }
        let mic_ready = self.prepare_mic_env(place.id, &token, &mut environment).await;
        let spawn = |token: &str| launch.message(place, token, &environment);
        let request = SpawnRequest { launch: &launch, spawn: &spawn };
        let (link, id, answer, start) = match self.ask_holder(place, &token, request).await {
            Ok(v) => v,
            Err(err) => {
                if mic_ready {
                    self.mic.unregister_terminal(place.id).await;
                }
                return Err(err);
            }
        };
        let link::Begun { started, folder } = match answer.await {
            Ok(Ok(begun)) => begun,
            Ok(Err(reason)) => {
                if mic_ready {
                    self.mic.unregister_terminal(place.id).await;
                }
                start.refused();
                if let Some(dispatch) = &launch.program.dispatch {
                    dispatch.refused();
                }
                bail!("{reason}");
            }
            Err(_) => {
                if mic_ready {
                    self.mic.unregister_terminal(place.id).await;
                }
                start.holder_gone();
                bail!("the holder stopped while starting {shown}");
            }
        };
        let program = match started.started {
            Some(at) => holder::sweep::Session { id: started.pid, started: Some(at) },
            None => holder::sweep::Session::of_program(started.pid),
        };
        let run = ProgramRun { link, id, start, program, cgroup: started.cgroup };
        Ok(Spawned { shown, screen, folder, run, mic_ready })
    }

    async fn prepare_mic_env(&self, terminal_id: u64, token: &str, environment: &mut Vec<(String, String)>) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(mic_home) = self.mic.helper_home() {
            let token_hash = holder::sweep::TokenHash::of(token);
            if self.mic.register_terminal(terminal_id, token_hash, crate::mic::host_pulse_from_env()).await {
                environment.extend(crate::mic::env_for_terminal(&mic_home, terminal_id));
                return true;
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (terminal_id, token, environment);
        false
    }

    async fn ask_holder(
        &self,
        place: &Place,
        token: &str,
        request: SpawnRequest<'_>,
    ) -> Result<(Arc<Link>, u64, link::Answer, StartInFlight)> {
        loop {
            let link = self.current_holder().await?;
            let Ok(id) = link.reserve() else { continue };
            let Some(mut start) = self.record_start(&link, id, place, token, request.launch.starter).await? else {
                continue;
            };
            let target = SpawnTarget { link: &link, id, token: start.token() };
            if let Some(answer) = self.commit_spawn(target, &request).await? {
                start.sent();
                return Ok((link, id, answer, start));
            }
        }
    }

    async fn commit_spawn(&self, target: SpawnTarget<'_>, request: &SpawnRequest<'_>) -> Result<Option<link::Answer>> {
        let source = request.launch.program.source.as_ref();
        request.launch.require_checked_holder(target.link)?;
        let _authority = if source.is_some() { Some(self.trust.changing.lock().await) } else { None };
        if let Some(source) = source {
            source.recheck(self).await?;
            source.checked().check_authority(self)?;
            source.checked().check_locked(self, &self.sessions.lock().unwrap())?;
            self.stops.before_checked_spawn();
        }
        let pin = request.launch.program.checked_folder.as_ref().map(|folder| folder.pin());
        let answer = self.ask_spawn(target.link, target.id, (request.spawn)(target.token)?, pin).ok();
        if answer.is_some()
            && let Some(dispatch) = &request.launch.program.dispatch
        {
            dispatch.sent();
        }
        Ok(answer)
    }
}

struct SpawnTarget<'a> {
    link: &'a Arc<Link>,
    id: u64,
    token: &'a str,
}

struct SpawnRequest<'a> {
    launch: &'a Launch<'a>,
    spawn: &'a (dyn Fn(&str) -> Result<ToHolder> + Sync),
}

impl Launch<'_> {
    fn require_checked_holder(&self, holder: &Link) -> Result<()> {
        let Some(source) = &self.program.source else {
            return Ok(());
        };
        ensure!(self.program.checked_folder.is_some(), "a checked launch needs a pinned source folder");
        let caps = &holder.hello.capabilities;
        ensure!(
            matches!(holder.speaks, link::Speaks::One) && caps.iter().any(|capability| capability == "checked-spawn"),
            "the holder cannot perform a checked launch"
        );
        if matches!(source, super::source::StartSource::Handover(_)) {
            ensure!(
                caps.iter().any(|capability| capability == yori_proto::capability::CHECKED_PTY_PASTE),
                "the holder cannot perform a checked handover paste"
            );
        }
        Ok(())
    }

    fn message(&self, place: &Place, token: &str, environment: &[(String, String)]) -> Result<ToHolder> {
        let terminal = place.name.clone().unwrap_or_else(|| place.number.to_string());
        let env = [
            ("TERM".into(), "xterm-256color".into()),
            ("YORI_SESSION".into(), place.session_name.clone()),
            ("YORI_TERMINAL".into(), terminal),
            (holder::sweep::TOKEN_VAR.into(), token.into()),
        ]
        .into_iter()
        .chain(environment.iter().cloned())
        .collect();
        if let Some(source) = &self.program.source {
            let spawn = yori_proto::holder::checked::Spawn {
                id: 0,
                name: place.address(),
                command: shown(&self.program.command),
                argv: self.program.command.clone().context("a checked launch needs a direct command")?,
                cwd: self.program.cwd.clone().context("a checked launch needs an exact folder")?,
                env,
                cols: self.program.cols,
                rows: self.program.rows,
            };
            return Ok(ToHolder::SpawnChecked { spawn, checks: Box::new(source.holder_checks()?) });
        }
        Ok(ToHolder::Spawn {
            id: 0,
            name: place.address(),
            command: shown(&self.program.command),
            argv: self.program.command.clone(),
            cwd: self.program.cwd.clone(),
            env,
            cols: self.program.cols,
            rows: self.program.rows,
        })
    }
}
