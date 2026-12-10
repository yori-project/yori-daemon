//! The invites this daemon issued: made, found, used, failed and pruned,
//! and what a session's end takes away with them.

use super::{Invite, MAX_INVITES, Trust, TrustRole, show_id};
use crate::key::PublicKey;
use anyhow::{Context as _, Result, bail};
use yori_proto::keeping::{OrUnknown, OtherKeys};

/// How many joins an invite takes: it goes with
/// the first let in, and once the last wasn't.
pub const MAX_JOIN_FAILURES: u32 = 3;

/// An invite someone joined with ([`Trust::use_invite`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsedInvite {
    pub id: u64,
    pub session: u64,
    /// The role it gave.
    pub role: TrustRole,
}

/// What [`Trust::forget_session`] took away.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Forgotten {
    /// The invites to it, by id.
    pub invites: Vec<u64>,
    /// The members who had a role in it.
    pub members: Vec<PublicKey>,
}

impl Trust {
    /// A new invite: `role` in `session` until
    /// `expires` (seconds since 1970), for one join, with a fresh key code
    /// whose tag no other invite has, kept as its salted verifier: the
    /// invite, and its code (to show once). Refused past [`MAX_INVITES`];
    /// an expired one is taken away only by [`Trust::prune_invites`], whose
    /// caller tells whoever waits on it, never here.
    pub fn add_invite(
        &mut self,
        session: u64,
        role: TrustRole,
        expires: u64,
    ) -> Result<(&Invite, crate::code::KeyCode)> {
        if self.invites.len() >= MAX_INVITES {
            bail!("this machine already has {MAX_INVITES} live invites: remove one first (`yori invite rm`)");
        }
        let id = loop {
            let mut b = [0u8; 8];
            getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("the OS gave no random numbers: {e}"))?;
            let id = u64::from_le_bytes(b);
            if id != 0 && self.invite(id).is_none() {
                break id;
            }
        };
        // At most 256 live invites among 65536 tags: a free one is found
        // within a few draws.
        let code = (0..64)
            .map(|_| crate::code::KeyCode::generate())
            .find(|c| c.as_ref().map_or(true, |c| !self.invites.iter().any(|i| i.tag == c.tag())))
            .context("no key code with a tag of its own was found")??;
        let salt = crate::code::Salt::generate()?;
        if self.decoys.is_none() {
            self.decoys = Some(crate::code::Decoys::new_secret()?);
        }
        let verifier = code.verifier(&salt).to_hex();
        let tag = code.tag();
        self.invites.push(Invite {
            id,
            session,
            role: OrUnknown::Known(role),
            expires,
            uses: 1,
            code: verifier,
            salt: salt.to_hex(),
            tag,
            failures: 0,
            anywhere: false,
            other: OtherKeys::default(),
        });
        Ok((self.invites.last().expect("just pushed"), code))
    }

    /// The live invite whose key code has tag `tag`, if one has.
    pub fn invite_tagged(&self, tag: u16, now: u64) -> Option<&Invite> {
        self.live_invites(now).find(|i| i.tag == tag)
    }

    pub fn invite(&self, id: u64) -> Option<&Invite> {
        self.invites.iter().find(|i| i.id == id)
    }

    /// The invites that still let someone in at `now`: not expired, with
    /// a use left, granting a role this release can read.
    pub fn live_invites(&self, now: u64) -> impl Iterator<Item = &Invite> {
        self.invites.iter().filter(move |i| i.lets_in(now).is_some())
    }

    /// Take invite `id` away (`yori invite rm`).
    pub fn remove_invite(&mut self, id: u64) -> Result<Invite> {
        let Some(i) = self.invites.iter().position(|i| i.id == id) else { bail!("there is no invite {}", show_id(id)) };
        Ok(self.invites.remove(i))
    }

    /// Take away every invite that expired by `now` or has no use left: the ids
    /// taken.
    pub fn prune_invites(&mut self, now: u64) -> Vec<u64> {
        let gone: Vec<u64> = self.invites.iter().filter(|i| !i.is_live(now)).map(|i| i.id).collect();
        self.invites.retain(|i| i.is_live(now));
        gone
    }

    /// Someone joined with invite `id`: `key` is given its
    /// role in its session, as a member called (about) `name`, and the
    /// invite has one use fewer (gone with its last). Refused if the invite
    /// doesn't let anyone in at `now` ([`Invite::lets_in`]).
    pub fn use_invite(&mut self, id: u64, key: PublicKey, name: &str, now: u64) -> Result<UsedInvite> {
        let found = self.invites.iter().enumerate().find(|(_, invite)| invite.id == id);
        let Some((i, role)) = found.and_then(|(i, invite)| Some((i, invite.lets_in(now)?))) else {
            bail!("that invite is no longer live")
        };
        let invite = UsedInvite { id, session: self.invites[i].session, role };
        self.give(key, name, invite.session, role, Some(id), now)?;
        self.invites[i].uses -= 1;
        if self.invites[i].uses == 0 {
            self.invites.remove(i);
        }
        Ok(invite)
    }

    /// Take one of invite `id`'s joins ([`MAX_JOIN_FAILURES`]), before
    /// anything about it is decided: whether it was the last. Refused if the
    /// invite isn't live at `now` or all its joins were taken. The invite
    /// stays, since the join that took the last may still be let in.
    pub fn take_a_join(&mut self, id: u64, now: u64) -> Result<bool> {
        let invite = self.invites.iter_mut().find(|i| i.id == id && i.lets_in(now).is_some());
        let Some(invite) = invite.filter(|i| !i.joins_all_taken()) else { bail!("that invite takes no more joins") };
        invite.failures += 1;
        Ok(invite.joins_all_taken())
    }

    /// Take away every invite whose joins were all taken: the ids taken.
    /// Only as a daemon starts, when none of those joins is under way.
    pub fn prune_joins_all_taken(&mut self) -> Vec<u64> {
        let gone: Vec<u64> = self.invites.iter().filter(|i| i.joins_all_taken()).map(|i| i.id).collect();
        self.invites.retain(|i| !i.joins_all_taken());
        gone
    }

    /// Session `session` is gone (its last terminal removed):
    /// its invites go, and every member's role in it, a member left with
    /// no session going too. Session ids are never used again, so nothing
    /// could match them later.
    pub fn forget_session(&mut self, session: u64) -> Forgotten {
        let invites: Vec<u64> = self.invites.iter().filter(|i| i.session == session).map(|i| i.id).collect();
        self.invites.retain(|i| i.session != session);
        let mut members = Vec::new();
        for m in self.members.iter_mut() {
            let before = m.sessions.len();
            m.sessions.retain(|s| s.session != session);
            if m.sessions.len() != before {
                members.push(m.key);
            }
        }
        self.members.retain(|m| !m.sessions.is_empty());
        Forgotten { invites, members }
    }
}

impl Invite {
    /// It is still kept at `now`: not expired, with a use left.
    pub fn is_live(&self, now: u64) -> bool {
        self.expires > now && self.uses > 0
    }

    /// The role it lets someone in with at `now`: none once it isn't
    /// live, or when the role it grants is a later release's that this
    /// one can't read.
    pub fn lets_in(&self, now: u64) -> Option<TrustRole> {
        self.role.known().copied().filter(|_| self.is_live(now))
    }

    /// Whether it takes no more joins. Not part of [`Invite::is_live`]: the
    /// join that took the last is still under way, and may be let in.
    pub fn joins_all_taken(&self) -> bool {
        self.failures >= MAX_JOIN_FAILURES
    }

    /// Its code's verifier, as it was kept: `None` if what the file holds
    /// isn't one (it then lets nobody in).
    pub fn verifier(&self) -> Option<crate::code::CodeHash> {
        crate::code::CodeHash::from_hex(self.code.expose()).ok()
    }

    /// The salt in its verifier: `None` if what the file holds isn't one.
    pub fn salt(&self) -> Option<crate::code::Salt> {
        crate::code::Salt::from_hex(&self.salt).ok()
    }
}
