//! The bounds a structure document is held to: a session's tabs and a
//! machine's pins, each checked whole before it is kept or sent.

use super::{
    MAX_GROUP_NAME, MAX_GROUPS, MAX_PANES, MAX_PINS, MAX_PINS_SIZE, MAX_STRUCTURE, MAX_TABS, Part, Pin, Pinned,
    RATIO_WHOLE, Tab, tree,
};
use std::collections::BTreeSet;

/// Whether `tabs` make a structure within its bounds: at most [`MAX_TABS`]
/// tabs, each one tree ([`tree`]) of at most [`MAX_PANES`] panes with
/// ratios within bounds, every id not 0 and used once, each terminal shown
/// in at most one pane, and at most [`MAX_STRUCTURE`] encoded. Which
/// terminals a session may show is the daemon's to check.
pub fn check_structure(tabs: &[Tab]) -> Result<(), String> {
    if tabs.len() > MAX_TABS {
        return Err(format!("a session has at most {MAX_TABS} tabs"));
    }
    let mut ids = BTreeSet::new();
    let mut shown = BTreeSet::new();
    for tab in tabs {
        check_tab(tab, &mut ids, &mut shown)?;
    }
    let size = postcard::to_stdvec(tabs).map_err(|e| e.to_string())?.len();
    if size > MAX_STRUCTURE {
        return Err(format!("the session's layout would take {size} bytes, more than the {MAX_STRUCTURE} kept"));
    }
    Ok(())
}

/// One tab of [`check_structure`]: its id and every part's taken from
/// `ids`, every pane's terminal from `shown`.
fn check_tab(tab: &Tab, ids: &mut BTreeSet<u64>, shown: &mut BTreeSet<u64>) -> Result<(), String> {
    take_id(ids, tab.id)?;
    tree(&tab.parts)?;
    let mut panes = 0;
    for part in &tab.parts {
        let id = match *part {
            Part::Pane { id, terminal } => {
                panes += 1;
                if !shown.insert(terminal) {
                    return Err(format!("terminal {} is in two panes", crate::id_address(terminal)));
                }
                id
            }
            Part::Split { id, ratio, .. } => {
                if ratio == 0 || ratio >= RATIO_WHOLE {
                    return Err(format!("a split's ratio is between 1 and {}, not {ratio}", RATIO_WHOLE - 1));
                }
                id
            }
        };
        take_id(ids, id)?;
    }
    if panes > MAX_PANES {
        return Err(format!("a tab has at most {MAX_PANES} panes"));
    }
    Ok(())
}

/// `id` taken from those a document uses: refused if it is 0 or already
/// taken.
fn take_id(ids: &mut BTreeSet<u64>, id: u64) -> Result<(), String> {
    if id == 0 || !ids.insert(id) {
        return Err(format!("the id {} is used twice", crate::id_address(id)));
    }
    Ok(())
}

/// Whether `name` may name a group: not empty, at most [`MAX_GROUP_NAME`]
/// characters, no control characters.
pub fn check_group_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("a group's name can't be empty".into());
    }
    if name.chars().count() > MAX_GROUP_NAME {
        return Err(format!("a group's name is at most {MAX_GROUP_NAME} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("a group's name can't hold control characters".into());
    }
    Ok(())
}

/// Whether `pinned` are a machine's pins within their bounds: at most
/// [`MAX_PINS`] pins and [`MAX_GROUPS`] groups, every group of at least two
/// pins with a name [`check_group_name`] takes, every id not 0 and used
/// once, every path absolute, at most [`crate::MAX_PATH`] bytes and pinned
/// once, and at most [`MAX_PINS_SIZE`] encoded.
pub fn check_pins(pinned: &[Pinned]) -> Result<(), String> {
    let mut seen = PinsSeen::default();
    for item in pinned {
        match item {
            Pinned::Pin(p) => seen.pin(p)?,
            Pinned::Group { id, name, pins: in_it } => seen.group(*id, name, in_it)?,
        }
    }
    if seen.pins > MAX_PINS {
        return Err(format!("a machine keeps at most {MAX_PINS} pins"));
    }
    if seen.groups > MAX_GROUPS {
        return Err(format!("a machine keeps at most {MAX_GROUPS} groups"));
    }
    let size = postcard::to_stdvec(pinned).map_err(|e| e.to_string())?.len();
    if size > MAX_PINS_SIZE {
        return Err(format!("the pins would take {size} bytes, more than the {MAX_PINS_SIZE} kept"));
    }
    Ok(())
}

/// What [`check_pins`] has met so far, in order.
#[derive(Default)]
struct PinsSeen {
    ids: BTreeSet<u64>,
    paths: BTreeSet<String>,
    pins: usize,
    groups: usize,
}

impl PinsSeen {
    /// A pin, at the top or in a group.
    fn pin(&mut self, p: &Pin) -> Result<(), String> {
        self.pins += 1;
        take_id(&mut self.ids, p.id)?;
        if p.path.len() > crate::MAX_PATH || !p.path.starts_with('/') || p.path.contains('\0') {
            return Err(format!("a pin's path is absolute and at most {} bytes", crate::MAX_PATH));
        }
        if !self.paths.insert(p.path.clone()) {
            return Err(format!("{} is pinned already", p.path));
        }
        Ok(())
    }

    /// A group, then each of its pins.
    fn group(&mut self, id: u64, name: &str, in_it: &[Pin]) -> Result<(), String> {
        self.groups += 1;
        take_id(&mut self.ids, id)?;
        check_group_name(name)?;
        if in_it.len() < 2 {
            return Err("a group holds at least two pins".into());
        }
        for p in in_it {
            self.pin(p)?;
        }
        Ok(())
    }
}
