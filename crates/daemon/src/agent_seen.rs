//! What each person has seen of the agents: kept with the
//! terminals' records, restored after a restart, and forgotten for anyone
//! no longer trusted.

use crate::terminal::Terminal;
use crate::{Daemon, state, terminal};
use std::sync::atomic::Ordering;
use yori_net::PublicKey;
use yori_net::trust::Trust;

impl Daemon {
    /// What each person has seen of `t`'s agent changed: its
    /// record keeps them, with the turns counted, as the terminal has them
    /// now (read under the records' lock, so two people's raises at once
    /// never leave the file with only one of them), written down soon, so a
    /// restart or a crash keeps them too.
    pub(crate) fn keep_seen(&self, t: &Terminal) {
        let key = (t.link().hello.instance, t.holder_id());
        let changed = {
            let mut records = self.records.lock().unwrap();
            let Some(r) = records.get_mut(&key) else { return };
            // Records, then the terminal: the order `knows_program_of` takes them in.
            let (turns, seen) = t.seen_now();
            let kept: Vec<(state::Seer, u64)> = seen
                .iter()
                .filter_map(|(person, turn)| match person {
                    terminal::Person::Owner => Some((state::Seer::Owners, *turn)),
                    terminal::Person::Key(key) => Some((state::Seer::Key(*key), *turn)),
                    // Never made, and never anyone after a restart.
                    terminal::Person::Connection(_) => None,
                })
                .collect();
            let changed = (r.turns, &r.seen) != (turns, &kept);
            (r.turns, r.seen) = (turns, kept);
            changed
        };
        if changed {
            self.save_seen();
        }
    }

    /// Write the records for what was seen, soon: one writer at a time, and
    /// every raise owed while it writes in its next write (people seeing
    /// turns as fast as they end cost one write after another, never a
    /// queue of them).
    fn save_seen(&self) {
        // A daemon that handed over leaves the file to the next one, which
        // may have read it already: what was seen meanwhile is told again by
        // the clients that saw it, once they are its.
        let handed_over = self.state_files.records.sealed.load(Ordering::SeqCst);
        if self.config.home.is_none() || self.state_files.records.left_alone.load(Ordering::SeqCst) || handed_over {
            return;
        }
        self.state_files.records.seen_owed.store(true, Ordering::SeqCst);
        if self.state_files.records.seen_writing.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            let Some(d) = me.upgrade() else { return };
            loop {
                d.state_files.records.seen_owed.store(false, Ordering::SeqCst);
                d.save_records_now();
                d.state_files.records.seen_writing.store(false, Ordering::SeqCst);
                if !d.state_files.records.seen_owed.load(Ordering::SeqCst)
                    || d.state_files.records.seen_writing.swap(true, Ordering::SeqCst)
                {
                    return;
                }
            }
        });
    }

    /// `t` (terminal `id` of holder instance `instance`) takes what its
    /// record kept of what each person has seen of its agent, and the turns
    /// counted then: after a planned restart its records
    /// carried the turns on already; after a crash they count on from here.
    pub(crate) fn restore_seen_of(&self, t: &Terminal, instance: u64, id: u64) {
        let kept = self.records.lock().unwrap().get(&(instance, id)).map(|r| (r.turns, r.seen.clone()));
        let Some((turns, seen)) = kept else { return };
        let seen = seen
            .into_iter()
            .map(|(by, turn)| match by {
                state::Seer::Owners => (terminal::Person::Owner, turn),
                state::Seer::Key(key) => (terminal::Person::Key(key), turn),
            })
            .collect();
        t.restore_seen(turns, seen);
    }

    /// Who this machine trusts changed: what anyone no longer trusted had
    /// seen of every terminal's agent is forgotten. This machine's owners
    /// stay, and so does a key the store still has any entry of, whether
    /// this release can read it or not.
    pub(crate) fn forget_seen_of_the_untrusted(&self) {
        // A trust store this build can't read says nothing of who is
        // trusted: nobody is forgotten for it.
        if self.identity.read(|_| ()).is_none() {
            return;
        }
        let trusted = |person: &terminal::Person| self.identity.read(|t| keeps_seen(t, person)).unwrap_or(true);
        let terminals = self.sessions.lock().unwrap().terminals();
        for t in terminals {
            if t.forget_seen(trusted) {
                self.keep_seen(&t);
            }
        }
    }
}

/// Whether what `person` has seen stays, as the trust store `trust` says:
/// anyone not known by a key, and a key the store has any entry of,
/// whether this release can read that entry or not. A key that can't be
/// one is never anyone's, and stays.
fn keeps_seen(trust: &Trust, person: &terminal::Person) -> bool {
    let terminal::Person::Key(key) = person else { return true };
    PublicKey::from_bytes(*key).map_or(true, |key| trust.name_of(&key).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_net::trust::Decoded;

    #[test]
    fn a_key_the_store_has_any_entry_of_keeps_what_it_has_seen() {
        let (relayed, gone) = (yori_net::DeviceKey::generate().unwrap(), yori_net::DeviceKey::generate().unwrap());
        let relayed = relayed.public();
        let written = format!(
            r#"{{"format": 1, "required": [], "devices": [{{"key": "{relayed}", "name": "relayed", "added": "relay", "since": 0}}]}}"#
        );
        let Decoded::Trust(trust) = Trust::decode(written.as_bytes()).unwrap() else { panic!("left alone") };
        assert!(keeps_seen(&trust, &terminal::Person::Key(*relayed.as_bytes())), "added in a way it can't read");
        assert!(!keeps_seen(&trust, &terminal::Person::Key(*gone.public().as_bytes())), "no longer trusted");
        assert!(keeps_seen(&trust, &terminal::Person::Owner));
    }
}
