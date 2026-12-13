//! A join that has its code: the waiting connection asked, the joiner asked
//! too, and with both yes the joiner recorded as a member with the invite's
//! role.

use super::join::Proved;
use super::joining::Hold;
use super::{Asked, role_word, tell};
use crate::identity::{self, Trusted};
use crate::peer_relay::PeerRelay;
use crate::{Daemon, TrustedConn, log};
use tokio::sync::oneshot;
use yori_net::join::unjoined_by;
use yori_net::pair::{self, Answer, Msg, Side, Unpaired, Wire};
use yori_net::quic::Connection;
use yori_net::trust::{Trust, show_id};
use yori_proto::{Happened, InviteEnd, JoinOutcome, ServerMsg};

/// What a joiner is told when whoever invited it stops waiting meanwhile.
const STOPPED_WAITING: &str = "nobody is there to let you in: whoever invited you stopped waiting";

impl Daemon {
    /// Ask the waiting connection whether the joiner, on `joiner`, may
    /// come in, while the joiner is asked too; with both yes, record it
    /// and tell the joiner.
    pub(super) async fn ask_and_record(
        &self,
        proved: &Proved,
        joiner: &Connection,
        code: &str,
        wire: &mut Wire,
        hold: &Hold<'_>,
    ) -> Result<(), String> {
        let answered = self.ask_the_inviter(proved, joiner, code).await?;
        self.both_say_yes(proved, answered, wire, hold).await?;
        self.record_the_joiner(proved, joiner, wire, hold).await
    }

    /// Ask whoever waits on the invite: where their answer comes, or why
    /// there is nobody to ask.
    async fn ask_the_inviter(
        &self,
        proved: &Proved,
        joiner: &Connection,
        code: &str,
    ) -> Result<oneshot::Receiver<bool>, String> {
        let Proved { invite, waiter, join, name } = proved;
        let (join, peer) = (*join, joiner.peer());
        let (answer, answered) = oneshot::channel();
        let nobody = || self.join_stopped(invite.id, join, STOPPED_WAITING);
        {
            // Asked only while its waiter is still there, under the waiters'
            // lock: one whose channel closed meanwhile refuses at once, and
            // one that closes after drops the answer (a refusal, not a
            // failure of the joiner's).
            let waiting = self.invites.waiting.lock().unwrap();
            if !waiting.get(&invite.id).is_some_and(|w| w.token == waiter.token) {
                return Err(nobody());
            }
            let asked = Asked { invite: invite.id, token: waiter.token, conn: waiter.conn, answer };
            self.invites.asked.lock().unwrap().insert(join, asked);
        }
        let (fingerprint, key) = (peer.fingerprint(), Some(*peer.as_bytes()));
        let asking = ServerMsg::JoinAsked { join, name: name.to_string(), fingerprint, code: code.into(), key };
        if !tell(waiter, asking).await {
            return Err(nobody());
        }
        Ok(answered)
    }

    /// Both people say yes, or why the join ends here.
    async fn both_say_yes(
        &self,
        proved: &Proved,
        answered: oneshot::Receiver<bool>,
        wire: &mut Wire,
        hold: &Hold<'_>,
    ) -> Result<(), String> {
        let Proved { invite, waiter, join, .. } = proved;
        let join = *join;
        // The inviter's answer, or none if they went away or the invite
        // ended meanwhile: neither is the joiner's failure, and the joiner
        // is told which, never that the codes didn't match.
        // A no frees the invite before the joiner hears it.
        let inviter = async {
            match answered.await {
                Ok(true) => Answer::Said(true),
                Ok(false) => {
                    hold.failed(self, waiter, join, unjoined_by(&Unpaired::No)).await;
                    Answer::Said(false)
                }
                Err(_) => Answer::GaveUp,
            }
        };
        // Only this side, the accepter, decides the time (as pairing): the
        // joiner waits for its word, so the two never disagree.
        match pair::confirm(Side::Accepter, wire, inviter, pair::people_time(), || {}).await {
            Ok(()) => Ok(()),
            Err(Unpaired::GaveUp) => Err(self.join_stopped(invite.id, join, STOPPED_WAITING)),
            Err(how) => {
                let why = unjoined_by(&how);
                hold.failed(self, waiter, join, why.clone()).await;
                Err(why)
            }
        }
    }

    /// Both said yes: the joiner is recorded, then that applied to any
    /// connection its key has, then answered.
    async fn record_the_joiner(
        &self,
        proved: &Proved,
        joiner: &Connection,
        wire: &mut Wire,
        hold: &Hold<'_>,
    ) -> Result<(), String> {
        let Proved { invite, waiter, join, name } = proved;
        let join = *join;
        let (peer, came) = (joiner.peer(), PeerRelay::of(joiner, None));
        let _one = self.trust.changing.lock().await;
        // Until every connection with the key has been told.
        let changing = self.changing_key(&peer);
        let (id, key, called) = (invite.id, peer, name.to_string());
        let now = identity::now();
        let using = move |t: &mut Trust| came.joined(t, &key, |t| t.use_invite(id, key, &called, now));
        let used = match self.write_trust(using).await {
            Ok(u) => u,
            Err(e) => {
                drop(changing);
                drop(_one);
                let why = self.join_stopped(invite.id, join, &format!("you weren't let in: {e:#}"));
                hold.failed(self, waiter, join, why.clone()).await;
                return Err(why);
            }
        };
        let trusted = self.identity.trusted(&peer);
        let live: Vec<TrustedConn> =
            self.trust.let_in.lock().unwrap().values().filter(|c| c.key == peer).cloned().collect();
        futures_util::future::join_all(live.into_iter().map(|c| self.apply_trust(c, trusted.as_ref()))).await;
        drop(changing);
        drop(_one);
        let member = self.identity.trusted(&peer).map(|t: Trusted| t.name).unwrap_or_else(|| name.to_string());
        let label = self.sessions.lock().unwrap().get(used.session).map(|s| s.name().to_string());
        let label = label.unwrap_or_else(|| yori_proto::id_address(used.session));
        log!(
            self.config.log,
            "yori: {member} ({}) joined {label} as {}, with invite {}",
            peer.fingerprint().short(),
            role_word(used.role),
            show_id(used.id)
        );
        // The role an invite gives is its use.
        let by = yori_proto::Person {
            name: member.clone(),
            fingerprint: Some(peer.fingerprint()),
            you: false,
            this_device: false,
        };
        self.record_in(used.session, Happened::InviteUsed { invite: used.id, by, role: used.role.into() });
        let let_in_by = *waiter.key.as_bytes();
        let joined = Msg::Joined { session: used.session, session_name: label, role: used.role, let_in_by };
        // Told after it is recorded: one that hung up meanwhile is still a
        // member, as the inviter is told.
        let _ = wire.send(&joined).await;
        tell(waiter, ServerMsg::JoinEnded { join, outcome: JoinOutcome::LetIn }).await;
        if self.identity.read(|t| t.invite(used.id).is_none()).unwrap_or(true) {
            let how = InviteEnd::Used { by: member.clone() };
            self.invite_ended(used.id, how).await;
        }
        Ok(())
    }
}
