//! Members: a connection joining a session, its role set, and
//! leaving it or every session, each terminal told.

use super::Sessions;
use crate::terminal::Who;
use yori_proto::Role;

impl Sessions {
    /// Connection `member` is in session `id` now, as `who` (already, or
    /// from now on). Its terminals' watchers are told.
    pub fn join(&mut self, id: u64, member: u64, who: Who) {
        self.join_by(id, member, who, None);
    }

    /// As [`Sessions::join`], a role lowered there by `by`, if an Owner did.
    fn join_by(&mut self, id: u64, member: u64, who: Who, by: Option<&Who>) {
        let Some(s) = self.by_id.get_mut(&id) else { return };
        if s.members.get(&member) != Some(&who) {
            s.members.insert(member, who);
            // Its terminals first (a driver the new role may not drive
            // stops driving, and says so), then the session's listing, so
            // no event shows a Viewer driving.
            s.tell_terminals(by);
            self.publish(id);
        }
    }

    /// Member `member` of session `id`, if it is one, has `role` there from
    /// now on, given by `by` where an Owner's `MemberRole`
    /// did it: every terminal it watches takes it at once
    /// (a driver who may no longer drive stops, the watchers told who
    /// lowered them), then the listing says so.
    pub fn set_role(&mut self, id: u64, member: u64, role: Role, by: Option<&Who>) {
        let Some(who) = self.by_id.get(&id).and_then(|s| s.members.get(&member)).cloned() else { return };
        self.join_by(id, member, Who { role, ..who }, by);
    }

    /// Connection `member` left session `id` (it is closing the channels
    /// of its terminals there). Its terminals' watchers are told, and the
    /// events (`MemberLeft`).
    pub fn leave(&mut self, id: u64, member: u64) {
        if let Some(s) = self.by_id.get_mut(&id)
            && s.members.remove(&member).is_some()
        {
            s.tell_terminals(None);
            self.publish(id);
        }
    }

    /// Connection `member` hung up: it is in no session any more.
    pub fn leave_all(&mut self, member: u64) {
        let mut left = Vec::new();
        for s in self.by_id.values_mut() {
            if s.members.remove(&member).is_some() {
                s.tell_terminals(None);
                left.push(s.id);
            }
        }
        for id in left {
            self.publish(id);
        }
    }
}
