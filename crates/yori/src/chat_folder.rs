//! What the command line tells this home's chat folder, as
//! the client crate does for the app: the joins `yori invite` is asked
//! about, by id, and the joiner a person let in remembered there, so this
//! home's client then adds exactly their device key to the session's chat once
//! they wait there; a machine `yori pair` let in as an owner, remembered as let
//! into every session there; and a machine `yori machines rm` or
//! `yori connect --uninstall` forgets, whose sessions' chats are deleted
//! at once.

use crate::Conn;
use crate::machines::{Target, machines, pick};
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::PathBuf;
use yori_client::SessionId;
use yori_client::session_chat::{LetIn, forget_machine_chats, let_in};
use yori_proto::{ClientMsg, InviteInfo, JoinOutcome};

/// The joins asked about and not ended yet: who each is, and their key.
pub struct Joins {
    asked: BTreeMap<u64, (String, Option<[u8; 32]>)>,
    /// Where a joiner let in is remembered: this home, the session's
    /// machine and the session; or why it can't be.
    into: Result<(PathBuf, [u8; 32], SessionId), String>,
    /// The joiner let in, and its key: let into the chat as the invite
    /// ends. An invite lets one person in (its one use), so there is one
    /// at most.
    let_in: Option<(String, [u8; 32])>,
    /// The invite's machine, when it isn't this one.
    on: Option<String>,
    /// This process's dials, which reach the invite's machine.
    dials: yori_client::Dials,
    /// The invite's session: by its name, as the machine resolves it, or
    /// its id when it has none.
    session: String,
}

impl Joins {
    /// The joins of `invite`, on the machine `target`, reached through
    /// `dials`.
    pub fn new(target: &Target, invite: &InviteInfo, dials: &yori_client::Dials) -> Joins {
        let into = place(target, invite).map_err(|e| format!("{e:#}"));
        let session = invite.session_name.clone().unwrap_or_else(|| yori_proto::id_address(invite.session));
        let on = target.name().map(String::from);
        Joins { asked: BTreeMap::new(), into, let_in: None, on, dials: dials.clone(), session }
    }

    /// The invite is over: the joiner it let in, if it did, is let into
    /// the session's chat by this client before it ends, and passed the
    /// chat this home keeps, when this home is in it; who can is said when
    /// it isn't.
    pub async fn let_into_chat(self) -> anyhow::Result<()> {
        if let Some((who, key)) = &self.let_in {
            crate::chat::let_into_chat(self.on.as_deref(), &self.session, who, *key, &self.dials).await;
        }
        Ok(())
    }

    /// Join `join` is asked about: `who`, with the device key `key`
    /// (`None` from a daemon before chat).
    pub fn asked(&mut self, join: u64, who: String, key: Option<[u8; 32]>) {
        self.asked.insert(join, (who, key));
    }

    /// Join `join` ended as `outcome`: who it was. One let in is
    /// remembered first; said when it can't be, since they then wait in
    /// the session's chat until an owner adds them.
    pub async fn ended(&mut self, join: u64, outcome: &JoinOutcome) -> String {
        let Some((who, key)) = self.asked.remove(&join) else { return "someone".into() };
        if let (JoinOutcome::LetIn, Some(key)) = (outcome, key) {
            match self.remember(key).await {
                Ok(()) => self.let_in = Some((who.clone(), key)),
                Err(why) => println!(
                    "(this home couldn't remember it for the session's chat, so they wait there until an owner adds them: {why})"
                ),
            }
        }
        who
    }

    async fn remember(&self, key: [u8; 32]) -> Result<(), String> {
        let (home, machine, session) = self.into.clone()?;
        remember_in(home, LetIn::into_session(machine, &session, key)).await
    }
}

/// The machine with the device key `device`, paired with `target` by a
/// code a person here confirmed, is an owner of `target` now: remembered
/// as let into every session there, so this home's client adds it to
/// each session's chat once it waits there, as the client crate's
/// pairings do for the app.
pub async fn remember_paired(target: &Target, device: [u8; 32]) -> Result<(), String> {
    let (home, machine) = home_and_machine(target).map_err(|e| format!("{e:#}"))?;
    remember_in(home, LetIn::as_owner(machine, device)).await
}

/// Remember `record` in the chat folder of `home`.
async fn remember_in(home: PathBuf, record: LetIn) -> Result<(), String> {
    // The chat folder's lock may be another client's for a moment.
    let remembered = tokio::task::spawn_blocking(move || let_in(&home, record)).await;
    remembered.map_err(|e| e.to_string())?.map_err(|failure| failure.to_string())
}

/// This home, the device key of the invite's machine, and its session.
fn place(target: &Target, invite: &InviteInfo) -> Result<(PathBuf, [u8; 32], SessionId)> {
    let (home, machine) = home_and_machine(target)?;
    Ok((home, machine, SessionId::new(yori_proto::id_address(invite.session))))
}

/// This home, and the device key of `target`.
fn home_and_machine(target: &Target) -> Result<(PathBuf, [u8; 32])> {
    let home = crate::home::path()?;
    let machine = match target {
        Target::Here => *yori_net::key::load(&home)?.public().as_bytes(),
        Target::On(machine) => machine.key,
    };
    Ok((home, machine))
}

/// Forgets the machine `who` names (`MachineRemove`), and deletes what
/// this home's chat folder keeps of its sessions' chats at once.
pub async fn forget_machine(conn: &mut Conn, who: &str) -> Result<()> {
    // One this home doesn't dial is the daemon's to refuse, in its words.
    match pick(&machines(conn).await?, who) {
        Ok(machine) => forget_dialed(conn, who, machine.key).await,
        Err(_) => conn.request(|id| ClientMsg::MachineRemove { id, who: who.to_string() }).await.map(|_| ()),
    }
}

/// Forgets the machine `who` names, whose device key is `key`
/// (`MachineRemove`), and deletes what this home's chat folder keeps of
/// its sessions' chats at once.
pub async fn forget_dialed(conn: &mut Conn, who: &str, key: [u8; 32]) -> Result<()> {
    conn.request(|id| ClientMsg::MachineRemove { id, who: who.to_string() }).await?;
    let home = crate::home::path()?;
    let forgotten: Result<(), _> = tokio::task::spawn_blocking(move || forget_machine_chats(&home, &key)).await?;
    forgotten.map_err(|failure| anyhow::anyhow!("{failure}"))
}
