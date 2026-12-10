//! Each session's tabs and splits and this machine's pins, kept with the
//! sessions: edits made under the sessions' lock, the
//! structure file's contents taken and given back, and which sessions are
//! shared.

use super::{Session, Sessions};
use crate::structure::body::{FilePins, SessionTabs, StructureFile};
use crate::structure::{self, Editing};
use anyhow::bail;
use std::collections::BTreeSet;
use yori_proto::{Arrange, PinEdit, Pins, Role};

impl Sessions {
    pub(super) fn structure_changed(&self) {
        if let Some(changed) = &self.on_structure {
            changed();
        }
    }

    /// The pins, as listings show them.
    fn pins_info(&self) -> Pins {
        Pins { pinned: self.pins.clone(), read_only: self.read_only.clone(), kept_unseen: self.kept_pins.unseen() }
    }

    /// The sessions shared now are `shared`: each that went
    /// solo drops its structure (every device keeps its own copy), and each
    /// that became shared has no tabs until an Owner's device gives it its
    /// first. Whether either changed is told to the events, and the
    /// structure file written when tabs went. Until first told, which
    /// sessions are shared isn't known, and none drops its structure.
    pub fn set_shared(&mut self, shared: BTreeSet<u64>) {
        let Some(was) = self.shared.replace(shared) else {
            let ids: Vec<u64> = self.by_id.keys().copied().collect();
            return self.shared_now(ids);
        };
        let changed = self.by_id.keys().copied().filter(|id| was.contains(id) != self.is_shared(*id)).collect();
        self.shared_now(changed);
    }

    /// Sessions `changed` became shared or went solo: each that went solo
    /// drops its structure, and each is told.
    fn shared_now(&mut self, changed: Vec<u64>) {
        let mut dropped = false;
        for id in changed {
            if !self.is_shared(id)
                && let Some(s) = self.by_id.get_mut(&id)
                && (!s.tabs.is_empty() || !s.kept_tabs.is_empty())
            {
                s.tabs.clear();
                s.kept_tabs = Default::default();
                self.structure_dropped.note(id);
                dropped = true;
            }
            self.publish(id);
        }
        self.waiting_tabs.retain(|id, _| self.shared.as_ref().is_some_and(|shared| shared.contains(id)));
        if dropped {
            self.structure_changed();
        }
    }

    /// How many solo sessions' tabs the structure file had as the daemon
    /// started, dropped then: said once
    /// in the log.
    pub fn take_dropped_solo(&mut self) -> usize {
        std::mem::take(&mut self.dropped_solo)
    }

    /// Whether session `id` is known to be shared now.
    pub fn is_shared(&self, id: u64) -> bool {
        self.shared.as_ref().is_some_and(|shared| shared.contains(&id))
    }

    /// The structure file the daemon kept, as it starts: each session takes
    /// its tabs as it comes back ([`Sessions::settle_structure`] once all
    /// have), and the pins are the machine's from now on. Only shared
    /// sessions take theirs: a solo session's are dropped, nothing copied,
    /// and the file is
    /// written again without them once the daemon has settled. While
    /// which sessions are shared isn't known, none is dropped.
    pub fn kept_structure(&mut self, file: StructureFile) {
        let keeps = |id: &u64| self.shared.as_ref().is_none_or(|shared| shared.contains(id));
        let (shared, solo): (Vec<_>, Vec<_>) = file.sessions.into_iter().partition(|(id, _)| keeps(id));
        solo.iter().for_each(|(id, _)| self.structure_dropped.note(*id));
        self.dropped_solo = solo.len();
        self.waiting_tabs = shared.into_iter().collect();
        self.pins = file.pins.shown;
        self.kept_pins = file.pins.kept;
        self.bringing_back = true;
        self.events.pins(self.pins_info());
    }

    /// The structure file is a later release's (`why`): it is left alone, and
    /// every edit is refused, saying so.
    pub fn structure_left_alone(&mut self, why: String) {
        self.read_only = Some(why);
        self.events.pins(self.pins_info());
        let ids: Vec<u64> = self.by_id.keys().copied().collect();
        for id in ids {
            self.publish(id);
        }
    }

    /// The daemon has brought back every terminal it could, and `there`
    /// are the sessions known to be there (`None`: which are isn't known):
    /// the tabs of a session that didn't come back and isn't there are
    /// forgotten, while those of one that may be there wait on, written
    /// back as they were read; and every session's panes of terminals it
    /// doesn't have leave its tabs.
    pub fn settle_structure(&mut self, there: Option<&BTreeSet<u64>>) {
        self.bringing_back = false;
        let ended = |id: &u64| there.is_some_and(|there| !there.contains(id));
        let gone: Vec<u64> = self.waiting_tabs.keys().copied().filter(ended).collect();
        for id in &gone {
            self.waiting_tabs.remove(id);
            self.structure_dropped.note(*id);
        }
        let forgotten = !gone.is_empty() || self.dropped_solo > 0;
        let ids: Vec<u64> = self.by_id.keys().copied().collect();
        for id in ids {
            self.publish(id);
        }
        if forgotten {
            self.structure_changed();
        }
    }

    /// Session `id`, which left the list, ended: the tabs it left waiting
    /// go, and the structure file is written without them.
    pub fn forget_waiting_tabs(&mut self, id: u64) {
        if self.waiting_tabs.remove(&id).is_some() {
            self.structure_dropped.note(id);
            self.structure_changed();
        }
    }

    /// What the structure file keeps now: every session's tabs (those that
    /// have any, shown or kept unseen) in the order sessions started, then
    /// those waiting for a session not here, the pins, and the sessions
    /// dropped since a write took that in; and the mark to give
    /// [`Sessions::structure_written`] once it is written.
    pub fn structure_file(&self) -> (StructureFile, u64) {
        let sessions = self.iter().filter(|s| !s.tabs.is_empty() || !s.kept_tabs.is_empty());
        let sessions = sessions.map(|s| (s.id, SessionTabs { shown: s.tabs.clone(), kept: s.kept_tabs.clone() }));
        let waiting = self.waiting_tabs.iter().map(|(id, tabs)| (*id, tabs.clone()));
        let pins = FilePins { shown: self.pins.clone(), kept: self.kept_pins.clone() };
        let (dropped, mark) = self.structure_dropped.noted();
        (StructureFile { sessions: sessions.chain(waiting).collect(), pins, dropped }, mark)
    }

    /// A structure file taken at `mark` ([`Sessions::structure_file`]) was
    /// written: the sessions it dropped are forgotten.
    pub fn structure_written(&mut self, mark: u64) {
        self.structure_dropped.written(mark);
    }

    /// Edits are refused from now on (the daemon is handing over): what
    /// [`Sessions::structure_file`] says now is the last of it.
    pub fn seal_structure(&mut self) {
        self.structure_sealed = true;
    }

    /// The handover failed: edits are taken again.
    pub fn unseal_structure(&mut self) {
        self.structure_sealed = false;
    }

    /// Why no edit may be made now, if none may: the daemon is handing
    /// over, or the structure file is left alone (`what`: the layout, the
    /// pins).
    fn refusing(&self, what: &str) -> anyhow::Result<()> {
        if self.structure_sealed {
            bail!("the daemon is restarting; try again in a moment");
        }
        if let Some(why) = &self.read_only {
            bail!("the {what} can't be changed: {why}");
        }
        Ok(())
    }

    /// One edit to session `id`'s structure, made `on` a device (its name,
    /// or this machine's): applied now, after every edit before it, or
    /// refused saying why, changing nothing. `may` is
    /// asked, under this lock, whether the asker may change the session's
    /// layout (its role there now), given the session's name,
    /// and answers with that role. Only a shared session has a structure: a
    /// solo session's edits are refused, and a shared one with no tabs yet
    /// takes its first from an Owner's device only, which every other edit
    /// waits for.
    pub fn arrange(
        &mut self,
        id: u64,
        edit: &Arrange,
        on: &str,
        may: impl FnOnce(&str) -> anyhow::Result<Role>,
    ) -> anyhow::Result<()> {
        let Some(s) = self.by_id.get(&id) else { bail!("the session ended meanwhile") };
        let role = may(&s.name)?;
        self.refusing("layout")?;
        match &self.shared {
            None => bail!("who {} is shared with can't be read now: its tabs are kept as they are", s.name),
            Some(shared) if !shared.contains(&id) => bail!("{} isn't shared: its tabs are each device's own", s.name),
            Some(_) => {}
        }
        if let Some(why) = s.kept_whole() {
            bail!(why);
        }
        if s.tabs.is_empty() && role != Role::Owner {
            bail!("{}'s tabs come from its owner's device first", s.name);
        }
        let Some(s) = self.by_id.get_mut(&id) else { bail!("the session ended meanwhile") };
        let terminals = &s.terminals;
        let address = |t: u64| terminals.iter().find(|x| x.id() == t).map(|x| x.address());
        let by = Editing { session: &s.name, terminal: &address, on, kept: &s.kept_tabs };
        let tabs = structure::arrange(&s.tabs, &mut s.gone, edit, &by)?;
        s.tabs = tabs;
        self.publish(id);
        self.structure_changed();
        Ok(())
    }

    /// One edit to this machine's pins, made `on` a device: applied, or
    /// refused saying why, changing nothing. The caller has checked the
    /// grant (an Owner of the machine) and resolved a new pin's folder.
    pub fn edit_pins(&mut self, edit: &PinEdit, on: &str) -> anyhow::Result<()> {
        self.refusing("pins")?;
        self.pins = structure::edit_pins(&self.pins, &self.kept_pins, &mut self.pins_gone, edit, on)?;
        self.events.pins(self.pins_info());
        self.structure_changed();
        Ok(())
    }
}

impl Session {
    /// Why its tabs can't be changed when its whole entry in the structure
    /// file is a later release's, kept as it is: its listing says so, and
    /// every edit is refused saying it.
    pub(super) fn kept_whole(&self) -> Option<String> {
        self.kept_tabs.whole().then(|| format!("{}'s tabs are a later release's: they are kept as they are", self.name))
    }
}
