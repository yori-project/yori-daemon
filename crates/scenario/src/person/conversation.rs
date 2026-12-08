//! An agent's conversation (S-131), through the protocol: the
//! stand-in agent started with a conversation's id in a folder that isn't
//! there, and its machine refusing the same conversation a second terminal
//! while it runs. What the app shows of it is the app's end's.

use super::{Person, Terminal};
use crate::Machine;
use crate::client::{self, Reply};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, Conversation};

/// The test catalog's stand-in agent, by its catalog id.
const STAND_IN: &str = "yori-fake-agent";

impl Person {
    /// Start the stand-in agent on `machine` with conversation `id`, as
    /// the app starts it, in the folder `name` of its home, which isn't
    /// there (no folder is made): a new session, named after it.
    pub async fn starts_the_agent_in_a_missing_folder(
        &self,
        machine: &Machine,
        name: &str,
        id: &str,
    ) -> Result<Terminal> {
        let what = format!("starts the stand-in agent with conversation {id} in a missing folder {name}");
        self.step(what, async {
            let c = self.client_on(machine)?;
            self.begin_step();
            let cwd = machine.home().join(name);
            if cwd.exists() {
                bail!("{} is there: it must be missing", cwd.display());
            }
            let conversation = Conversation { program: STAND_IN.into(), id: id.into() };
            let stand_in = machine.home().join(crate::stand_ins::STAND_INS).join(STAND_IN).display().to_string();
            let create = |rid| ClientMsg::Create {
                id: rid,
                name: None,
                command: Some(vec![stand_in.clone(), "--session-id".into(), id.into()]),
                cwd: Some(cwd.display().to_string()),
                cols: client::COLS,
                rows: client::ROWS,
                keep: None,
                conversation: Some(conversation),
            };
            match c.request(create, crate::PROCESS_TIMEOUT).await? {
                Some(Reply::Created(address)) => Ok(Terminal::first_in(machine, name).beside(&address)),
                Some(other) => bail!("{self} was answered {other:?} to starting the stand-in agent"),
                None => bail!("{self} got no answer from the daemon within {}", client::secs(crate::PROCESS_TIMEOUT)),
            }
        })
        .await
    }

    /// Make the folder `name` in `machine`'s home.
    pub async fn makes_the_folder(&self, machine: &Machine, name: &str) -> Result<()> {
        let folder = machine.home().join(name);
        self.step(format!("makes the folder {name} on {}", machine.name()), async move {
            std::fs::create_dir_all(&folder).map_err(|e| anyhow::anyhow!("making {}: {e}", folder.display()))
        })
        .await
    }

    /// Ask `t`'s machine to start the stand-in agent in `t`'s session,
    /// running conversation `id`, as a resume does, and be refused with
    /// words that contain `refusal`.
    pub async fn is_refused_resuming(&self, t: &Terminal, id: &str, refusal: &str) -> Result<()> {
        let what = format!("is refused starting conversation {id} in {}", t.session);
        self.step(what, async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            let conversation = Conversation { program: STAND_IN.into(), id: id.into() };
            let start = |rid| ClientMsg::Start {
                id: rid,
                session: t.session.clone(),
                name: None,
                command: Some(vec![STAND_IN.into(), "--resume".into(), id.into()]),
                cwd: None,
                cols: client::COLS,
                rows: client::ROWS,
                keep: None,
                conversation: Some(conversation),
            };
            match c.request(start, CHECK_TIMEOUT).await? {
                Some(Reply::Error(e)) if e.contains(refusal) => Ok(()),
                Some(other) => bail!("{self} was answered {other:?}, not refused with {refusal:?}"),
                None => bail!("{self} got no answer from the daemon within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }
}

impl Terminal {
    /// The terminal at `address` (`api/2`) of this one's session.
    pub fn beside(&self, address: &str) -> Terminal {
        Terminal {
            machine: self.machine.clone(),
            session: self.session.clone(),
            name: address.into(),
            address: address.into(),
        }
    }
}
