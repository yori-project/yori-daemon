//! A request on channel 0, answered there with its id: each checked against
//! the connection's grant and handed to what does it.

mod ending;
mod keeping;
mod membership;
mod removing;
mod restarting;
mod starting;

use crate::conn::Conn;
use crate::{Daemon, terminal, update, worktrees};
use anyhow::{Result, bail};
use starting::NewTerminal;
use yori_proto::{self as proto, ClientMsg, ServerMsg};

impl Daemon {
    /// A request, on channel 0. Each is answered there, with its id: by
    /// the area it belongs to, which sends the answer itself where it is
    /// more than one message.
    pub(crate) async fn request(&self, conn: &Conn, msg: ClientMsg) -> Result<()> {
        let routed = self.session_request(conn, msg).await?;
        let routed = match routed {
            Routed::NotMine(msg) => self.terminal_request(conn, *msg).await?,
            done => done,
        };
        let routed = match routed {
            Routed::NotMine(msg) => self.machine_request(conn, *msg).await?,
            done => done,
        };
        let routed = match routed {
            Routed::NotMine(msg) => self.files_request(conn, *msg).await?,
            done => done,
        };
        let routed = match routed {
            Routed::NotMine(msg) => self.trust_request(conn, *msg).await?,
            done => done,
        };
        let routed = match routed {
            Routed::NotMine(msg) => self.machines_request(conn, *msg).await?,
            done => done,
        };
        let routed = match routed {
            Routed::NotMine(msg) => self.joining_request(conn, *msg).await?,
            done => done,
        };
        let routed = match routed {
            Routed::NotMine(msg) => self.together_request(conn, *msg).await?,
            done => done,
        };
        match routed {
            Routed::Answered(Some(reply)) => Ok(conn.out.send((0, *reply)).await?),
            Routed::Answered(None) => Ok(()),
            Routed::NotMine(other) => bail!("{} goes on a terminal's channel, not channel 0", other.kind()),
        }
    }

    /// Sessions, and attaching to their terminals.
    async fn session_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::Subscribe { id, session, after } => {
                return self.subscribe(conn, id, session, after).await.map(answered_itself);
            }
            ClientMsg::Create { id, name, command, cwd, cols, rows, keep, conversation } => {
                let new = NewTerminal { name, command, cwd, cols, rows, keep, conversation };
                self.create_session(conn, id, new).await?
            }
            ClientMsg::Start { id, session, name, command, cwd, cols, rows, keep, conversation } => {
                let new = NewTerminal { name, command, cwd, cols, rows, keep, conversation };
                self.start_terminal(conn, id, &session, new).await?
            }
            ClientMsg::Join { id, session } => self.join_session(conn, id, &session)?,
            ClientMsg::Leave { id, session } => self.leave_session(conn, id, &session).await?,
            ClientMsg::Attach { id, terminal, cols, rows } => {
                return self.attach(conn, id, &terminal, cols, rows, None).await.map(answered_itself);
            }
            ClientMsg::AttachWithHistory { id, terminal, cols, rows, lines } => {
                return self.attach(conn, id, &terminal, cols, rows, Some(lines)).await.map(answered_itself);
            }
            ClientMsg::Kill { id, terminal } => self.kill_terminal(conn, id, &terminal)?,
            ClientMsg::KillAll { id, session } => self.kill_session(conn, id, &session)?,
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }

    /// A terminal kept, ended, moved, or asked by an agent: orchestration
    /// (`orchestrate.rs`).
    async fn terminal_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::Remove { id, terminal } => self.remove_exited(conn, id, &terminal).await?,
            ClientMsg::Keep { id, terminal, keep } => self.keep_terminal(conn, id, &terminal, keep).await?,
            ClientMsg::Run { id, name, command, cwd, outlive } => {
                let _one = self.helpers_starting.lock().await;
                self.run_helper(conn, id, name, command, cwd, outlive).await?
            }
            ClientMsg::Send { id, terminal, text, enter } => {
                if text.len() > proto::MAX_SEND {
                    bail!("at most {} bytes are sent at once, not {}", proto::MAX_SEND, text.len());
                }
                self.agent_types(conn, id, &terminal, terminal::AgentTyping::Text { text, enter }).await?
            }
            ClientMsg::Keys { id, terminal, keys } => {
                if keys.len() > proto::MAX_KEYS {
                    bail!("at most {} keys are pressed at once, not {}", proto::MAX_KEYS, keys.len());
                }
                if let Some(k) = keys.iter().find(|k| !k.key.is_valid()) {
                    bail!("there is no key {:?} to press: nothing was sent", k.key);
                }
                self.agent_types(conn, id, &terminal, terminal::AgentTyping::Keys(keys)).await?
            }
            ClientMsg::Read { id, terminal, history } => self.read_text(conn, id, &terminal, history).await?,
            ClientMsg::Caller { id } => self.caller_reply(conn, id),
            ClientMsg::MovePrivate { id, terminal } => {
                let _one = self.moving.lock().await;
                self.move_private(conn, id, &terminal).await?
            }
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }

    /// The machine itself: its status and ports, updating and restarting
    /// it, and its sessions' histories.
    async fn machine_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::Status { id } => {
                if !conn.grant.owns_machine() {
                    bail!("only an owner of this machine can see its status");
                }
                ServerMsg::Status { id, status: self.status(), limits: self.limits_status().await }
            }
            ClientMsg::Ports { id } => ServerMsg::PortList { id, ports: self.ports_of_user(conn).await? },
            ClientMsg::Update { id, version } => self.update_machine(conn, id, version).await?,
            ClientMsg::LastUpdate { id } => {
                if !conn.grant.owns_machine() {
                    bail!("only an owner of this machine can see how it was updated");
                }
                let update = self.config.home.as_deref().and_then(update::last);
                ServerMsg::LastUpdate { id, update }
            }
            ClientMsg::Handover { id, successor, check, .. } => {
                let terminals = self.restart_by_handover(conn, &successor, check).await?;
                ServerMsg::HandoverOk { id, terminals }
            }
            ClientMsg::HandoverInPlace { id, successor, .. } => self.restart_in_place(conn, id, &successor).await?,
            ClientMsg::SessionHistory { id, session, before, limit } => {
                let (entries, more) = self.session_history(conn, &session, before, limit)?;
                ServerMsg::SessionHistory { id, entries, more }
            }
            ClientMsg::SessionsEnded { id } => {
                if !conn.grant.owns_machine() {
                    bail!("only an owner of this machine can see the histories of its sessions");
                }
                ServerMsg::SessionsEnded { id, sessions: self.history.ended() }
            }
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }

    /// Commands, files and worktrees on the machine.
    async fn files_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::Exec { id, argv, cwd, env, stdin, timeout } => {
                return self.exec(conn, id, argv, cwd, env, stdin, timeout).await.map(answered_itself);
            }
            ClientMsg::ReadFile { id, path } => return self.read_file(conn, id, path).await.map(answered_itself),
            ClientMsg::WriteFile { id, path, size, unchanged } => {
                return self.write_file(conn, id, path, size, unchanged).await.map(answered_itself);
            }
            ClientMsg::EditFile { id, path, edits, unchanged } => {
                self.edit_file(conn, id, path, edits, unchanged).await?
            }
            ClientMsg::ListFolder { id, path } => self.list_folder(conn, id, path).await?,
            ClientMsg::Put { id, terminal, name, size } => {
                return self.put(conn, id, terminal, name, size).await.map(answered_itself);
            }
            ClientMsg::Worktrees { id } => return self.worktrees(conn, id).await.map(answered_itself),
            ClientMsg::RemoveWorktree { id, path, force, delete_branch } => {
                self.remove_worktree(conn, id, &path, worktrees::Asked { force, delete_branch }).await?
            }
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }

    /// Who this machine trusts, and leaving it for good.
    async fn trust_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::Key { id, new } => ServerMsg::Key { id, key: self.key(conn, new).await? },
            ClientMsg::Net { id } => ServerMsg::Net { id, net: self.net(conn)? },
            ClientMsg::Trust { id } => ServerMsg::Trust { id, trust: self.trust_info(conn)? },
            ClientMsg::Untrust { id, who, session, check } => {
                ServerMsg::Untrusted { id, untrusted: self.untrust(conn, &who, session.as_deref(), check).await? }
            }
            ClientMsg::TrustName { id, who, name } => {
                self.trust_name(conn, &who, &name).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::MemberRole { id, who, session, role } => {
                self.member_role(conn, &who, &session, role).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::TrustAdd { id, key, name } => {
                ServerMsg::Trusted { id, device: self.trust_add(conn, key, &name).await? }
            }
            // It answers itself: before the daemon, perhaps left with
            // nobody to let in, stops listening.
            ClientMsg::LeaveForGood { id, session } => {
                return self.leave_for_good(conn, id, &session).await.map(answered_itself);
            }
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }

    /// The machines this home dials, their relays and their forwards.
    async fn machines_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::Machines { id } => ServerMsg::Machines { id, machines: self.machines(conn)? },
            ClientMsg::MachineAdd { id, key, name, addresses, gives, let_in_by } => {
                self.machine_add(conn, id, crate::adding_machines::Asked { key, name, addresses, gives, let_in_by })
                    .await?
            }
            ClientMsg::Relay(ask) => return self.relay_ask(conn, ask).await.map(answered_itself),
            ClientMsg::Forwarding(ask) => return self.forward_ask(conn, ask).await.map(answered_itself),
            ClientMsg::MachineRemove { id, who } => {
                self.machine_remove(conn, &who).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::MachineName { id, who, name } => {
                self.machine_name(conn, &who, &name).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::MachineReached { id, key, refused } => {
                self.machine_reached(conn, key, refused).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::ReachedMachine { id, key, kind } => {
                self.reached_machine(conn, key, kind).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::MachineSsh { id, who, ssh } => {
                self.machine_ssh(conn, &who, ssh).await?;
                ServerMsg::Done { id }
            }
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }

    /// Invites, pairing and the machines nearby.
    async fn joining_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::Invite { id, session, role, expires } => {
                let invited = crate::invites::Invited::nearby(&session, role, expires);
                return self.invite(conn, id, invited).await.map(answered_itself);
            }
            ClientMsg::InviteWait { id, invite } => {
                return self.invite_wait(conn, id, invite).await.map(answered_itself);
            }
            ClientMsg::Invites { id } => ServerMsg::Invites { id, invites: self.invites_info(conn)? },
            ClientMsg::InviteRemove { id, invite } => {
                self.invite_remove(conn, invite).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::PairOpen { id } => return self.pair_open(conn, id, None).await.map(answered_itself),
            ClientMsg::PairDial { id, address, key, fingerprint, both, name } => {
                let dialing = self.pair_dial(conn, id, address, key, fingerprint, both, name);
                return dialing.await.map(answered_itself);
            }
            ClientMsg::Nearby { id } => ServerMsg::Nearby { id, machines: self.nearby(conn).await? },
            ClientMsg::WatchNearby { id } => return self.watch_nearby(conn, id).await.map(answered_itself),
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }

    /// What a session's people share: its chat (`chat_relay`), its layout
    /// and the pins.
    async fn together_request(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        let reply = match msg {
            ClientMsg::ChatWatch { id, session } => {
                return self.chat_watch(conn, id, &session).await.map(answered_itself);
            }
            chat @ (ClientMsg::ChatOpen { .. }
            | ClientMsg::ChatPost { .. }
            | ClientMsg::ChatKeyPackages { .. }
            | ClientMsg::ChatKeyPackage { .. }
            | ClientMsg::ChatTaken { .. }
            | ClientMsg::ChatCannotFollow { .. }
            | ClientMsg::ChatDrop { .. }
            | ClientMsg::ChatRead { .. }) => self.chat_request(conn, chat).await?,
            ClientMsg::Arrange { id, session, edit } => {
                self.arrange(conn, &session, &edit).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::EditPins { id, edit } => {
                self.edit_pins(conn, edit).await?;
                ServerMsg::Done { id }
            }
            other => return Ok(Routed::NotMine(Box::new(other))),
        };
        Ok(Routed::Answered(Some(Box::new(reply))))
    }
}

/// What an area made of a request on channel 0, passed from area to
/// area: each message boxed, as either may be hundreds of bytes.
enum Routed {
    /// Answered: with this reply, to send on channel 0, or none where the
    /// area answered it itself.
    Answered(Option<Box<ServerMsg>>),
    /// Not one of the area's own.
    NotMine(Box<ClientMsg>),
}

/// A request whose area sent its answer itself.
fn answered_itself((): ()) -> Routed {
    Routed::Answered(None)
}
