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
    /// A request, on channel 0. Each is answered there, with its id.
    pub(crate) async fn request(&self, conn: &Conn, msg: ClientMsg) -> Result<()> {
        let reply = match msg {
            ClientMsg::Subscribe { id, session, after } => return self.subscribe(conn, id, session, after).await,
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
                return self.attach(conn, id, &terminal, cols, rows, None).await;
            }
            ClientMsg::AttachWithHistory { id, terminal, cols, rows, lines } => {
                return self.attach(conn, id, &terminal, cols, rows, Some(lines)).await;
            }
            ClientMsg::Kill { id, terminal } => self.kill_terminal(conn, id, &terminal)?,
            ClientMsg::KillAll { id, session } => self.kill_session(conn, id, &session)?,
            ClientMsg::EndChecked { id, terminal, others } => self.end_checked(conn, id, &terminal, &others).await,
            ClientMsg::Remove { id, terminal } => self.remove_exited(conn, id, &terminal).await?,
            ClientMsg::Keep { id, terminal, keep } => self.keep_terminal(conn, id, &terminal, keep).await?,
            ClientMsg::Status { id } => {
                if !conn.grant.owns_machine() {
                    bail!("only an owner of this machine can see its status");
                }
                ServerMsg::Status { id, status: self.status(), limits: self.limits_status().await }
            }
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
            ClientMsg::Exec { id, argv, cwd, env, stdin, timeout } => {
                return self.exec(conn, id, argv, cwd, env, stdin, timeout).await;
            }
            ClientMsg::ReadFile { id, path } => return self.read_file(conn, id, path).await,
            ClientMsg::WriteFile { id, path, size, unchanged } => {
                return self.write_file(conn, id, path, size, unchanged).await;
            }
            ClientMsg::EditFile { id, path, edits, unchanged } => {
                self.edit_file(conn, id, path, edits, unchanged).await?
            }
            ClientMsg::ListFolder { id, path } => self.list_folder(conn, id, path).await?,
            ClientMsg::Put { id, terminal, name, size } => return self.put(conn, id, terminal, name, size).await,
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
            ClientMsg::Machines { id } => ServerMsg::Machines { id, machines: self.machines(conn)? },
            ClientMsg::MachineAdd { id, key, name, addresses, gives, let_in_by } => {
                self.machine_add(conn, id, crate::adding_machines::Asked { key, name, addresses, gives, let_in_by })
                    .await?
            }
            ClientMsg::Invite { id, session, role, expires } => {
                return self.invite(conn, id, crate::invites::Invited::nearby(&session, role, expires)).await;
            }
            ClientMsg::Relay(ask) => return self.relay_ask(conn, ask).await,
            ClientMsg::InviteWait { id, invite } => return self.invite_wait(conn, id, invite).await,
            ClientMsg::Invites { id } => ServerMsg::Invites { id, invites: self.invites_info(conn)? },
            ClientMsg::InviteRemove { id, invite } => {
                self.invite_remove(conn, invite).await?;
                ServerMsg::Done { id }
            }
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
            ClientMsg::PairOpen { id } => return self.pair_open(conn, id, None).await,
            ClientMsg::PairDial { id, address, key, fingerprint, both, name } => {
                return self.pair_dial(conn, id, address, key, fingerprint, both, name).await;
            }
            ClientMsg::Nearby { id } => ServerMsg::Nearby { id, machines: self.nearby(conn).await? },
            ClientMsg::WatchNearby { id } => return self.watch_nearby(conn, id).await,
            ClientMsg::Worktrees { id } => return self.worktrees(conn, id).await,
            // Chat: `chat_relay`.
            ClientMsg::ChatWatch { id, session } => return self.chat_watch(conn, id, &session).await,
            chat @ (ClientMsg::ChatOpen { .. }
            | ClientMsg::ChatPost { .. }
            | ClientMsg::ChatKeyPackages { .. }
            | ClientMsg::ChatKeyPackage { .. }
            | ClientMsg::ChatTaken { .. }
            | ClientMsg::ChatCannotFollow { .. }
            | ClientMsg::ChatDrop { .. }
            | ClientMsg::ChatRead { .. }) => self.chat_request(conn, chat).await?,
            ClientMsg::RemoveWorktree { id, path, force, delete_branch } => {
                self.remove_worktree(conn, id, &path, worktrees::Asked { force, delete_branch }).await?
            }
            ClientMsg::Arrange { id, session, edit } => {
                self.arrange(conn, &session, &edit).await?;
                ServerMsg::Done { id }
            }
            ClientMsg::EditPins { id, edit } => {
                self.edit_pins(conn, edit).await?;
                ServerMsg::Done { id }
            }
            // It answers itself: before the daemon, perhaps left with
            // nobody to let in, stops listening.
            ClientMsg::LeaveForGood { id, session } => return self.leave_for_good(conn, id, &session).await,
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
            // Orchestration: `orchestrate.rs`.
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
            other => bail!("{} goes on a terminal's channel, not channel 0", other.kind()),
        };
        conn.out.send((0, reply)).await?;
        Ok(())
    }
}
