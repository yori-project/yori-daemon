//! What a machine's daemon has written down of its kept terminals, read with
//! the daemon's own reader of its sessions file (`yori_daemon::state`).

use anyhow::bail;
use yori_daemon::state::{Loaded, SessionsFile};
use yori_scenario::{Expect, Machine, Terminal, secs};

/// What a machine's daemon has written down of its kept terminals.
pub trait MachineKeptFolders {
    /// Its daemon has written down `folder` as kept terminal `t`'s last
    /// known folder (in `state/sessions.state`), where it comes back.
    fn has_written_down_the_folder_of(&self, t: &Terminal, folder: &str) -> Expect<'_>;
}

impl MachineKeptFolders for Machine {
    fn has_written_down_the_folder_of(&self, t: &Terminal, folder: &str) -> Expect<'_> {
        let (session, number) =
            (t.session().to_string(), t.address().rsplit('/').next().and_then(|n| n.parse::<u32>().ok()));
        let folder = folder.to_string();
        let what = format!("has written down {folder} as kept terminal {t}'s folder");
        state_says(self, what, move |file| {
            file.sessions
                .iter()
                .filter(|s| s.name == session)
                .flat_map(|s| &s.terminals)
                .any(|e| Some(e.number) == number && e.keep && e.folder.as_deref() == Some(folder.as_str()))
        })
    }
}

/// `machine`'s daemon has written `state/sessions.state` so that `says`
/// holds (it writes in the background, just after a change): waited for, so
/// a reboot right after loses nothing a real one wouldn't.
fn state_says(machine: &Machine, what: String, says: impl Fn(&SessionsFile) -> bool + Send + 'static) -> Expect<'_> {
    let home = machine.home().to_path_buf();
    Expect::new(machine.steps().clone(), machine.name(), what.clone(), move |within| async move {
        // Behind a lock, so the step's future is `Send` however `says` is.
        let says = std::sync::Mutex::new(says);
        let (home, says) = (&home, &says);
        let read = move || async move {
            let read = home.clone();
            match tokio::task::spawn_blocking(move || yori_daemon::state::load_sessions(&read)).await {
                Ok(Ok(Loaded::Read { value, .. })) if (says.lock().unwrap())(&value) => Ok(Ok(())),
                Ok(_) => Err(()),
                Err(e) => Ok(Err(anyhow::Error::from(e))),
            }
        };
        match yori_scenario::poll(within, read).await {
            Ok(read) => read,
            Err(()) => bail!("expected: {} {what}\nstill not so after {}", machine.name(), secs(within)),
        }
    })
}
