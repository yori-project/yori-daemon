//! A person's app pinning a machine's folders and dragging pins into groups
//! (`EditPins`), and the pins it sees, written as paths under the machine's
//! home.

use crate::Machine;
use crate::client::{self, Client, Reply};
use crate::person::Person;
use crate::person::added_client::PinDrag;
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use yori_proto::structure::fresh_id;
use yori_proto::{ClientMsg, PinEdit, Pinned, Pins};

impl Person {
    /// Pin `folder` (under `machine`'s home) on `machine`: in the app for
    /// an app person (`pin.add`), else by the protocol.
    pub async fn pins(&self, machine: &Machine, folder: &str) -> Result<()> {
        if let Some(added) = &self.0.added {
            return added.pins(self, machine, folder).await;
        }
        self.step(format!("pins {folder} on {}", machine.name()), async {
            let c = self.app_on(machine).await?;
            let path = machine.home().join(folder).to_string_lossy().into_owned();
            self.edit_pins(&c, PinEdit::Pin { pin: fresh_id(), path, before: None }).await
        })
        .await
    }

    /// Drag the pin of `folder` onto the pin of `onto`, making a group of
    /// the two (or adding it to `onto`'s group): in the app for an app
    /// person, else by the protocol.
    pub async fn drags_pin_onto(&self, machine: &Machine, folder: &str, onto: &str) -> Result<()> {
        if let Some(added) = &self.0.added {
            return added.drags_pin_onto(self, PinDrag { machine, folder, onto }).await;
        }
        self.step(format!("drags the pin of {folder} onto {onto} on {}", machine.name()), async {
            let c = self.app_on(machine).await?;
            let pin = self.pin_of(&c, machine, folder)?;
            let onto = self.pin_of(&c, machine, onto)?;
            self.edit_pins(&c, PinEdit::Group { pin, onto, group: fresh_id() }).await
        })
        .await
    }

    /// As [`Person::arrange`], for the pins.
    async fn edit_pins(&self, c: &Client, edit: PinEdit) -> Result<()> {
        self.begin_step();
        let done = edit.clone();
        match c.request(|id| ClientMsg::EditPins { id, edit }, CHECK_TIMEOUT).await? {
            Some(Reply::Done) => {
                let shown = c
                    .wait_for(CHECK_TIMEOUT, |v| {
                        let pins = v.subscription.as_ref()?.pins.as_ref()?;
                        pins_show(pins, &done).then_some(())
                    })
                    .await;
                shown.with_context(|| format!("{self}'s edit to the pins was done but never shown"))
            }
            Some(Reply::Error(e)) => bail!("{self}'s edit to the pins was refused: {e}"),
            Some(other) => bail!("{self} was answered {other:?} to an edit of the pins"),
            None => bail!("{self} got no answer to an edit of the pins within {}", client::secs(CHECK_TIMEOUT)),
        }
    }
}

impl Person {
    /// Their app is sent no pins of `machine` at all: they aren't an owner
    /// of it. Checks what their subscription's snapshot
    /// said.
    pub fn sees_no_pins(&self, machine: &Machine) -> Expect<'_> {
        let machine = machine.clone();
        let what = format!("is sent none of {}'s pins", machine.name());
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |_| async move {
            let c = self.app_on(&machine).await?;
            match c.with(|v| v.subscription.as_ref().map(|s| s.pins.clone())) {
                Some(None) => Ok(()),
                Some(Some(pins)) => {
                    bail!("expected: {self} {what}\nthey were sent {}", pins_of(&pins, &real_home(&machine)))
                }
                None => bail!("{self} never subscribed"),
            }
        })
    }

    /// Their app shows `machine`'s pins as `pins` (see the module's docs).
    pub fn sees_pins(&self, machine: &Machine, pins: &str) -> Expect<'_> {
        let (machine, want) = (machine.clone(), pins.to_string());
        let what = format!("sees {}'s pins as {want}", machine.name());
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.app_on(&machine).await?;
            let home = real_home(&machine);
            let shown = c
                .wait_for(within, |v| {
                    let pins = v.subscription.as_ref()?.pins.as_ref()?;
                    (pins_of(pins, &home) == want).then_some(())
                })
                .await;
            if shown.is_some() {
                return Ok(());
            }
            let now = c.with(|v| v.subscription.as_ref().and_then(|s| s.pins.clone()));
            bail!(
                "expected: {self} {what}\nstill not so after {}; they see {}",
                client::secs(within),
                now.map_or_else(|| "no pins at all (none were sent)".into(), |p| pins_of(&p, &home))
            )
        })
    }
}

impl Person {
    /// Their connection to `machine`, subscribed.
    async fn app_on(&self, machine: &Machine) -> Result<Arc<Client>> {
        let c = self.client_on(machine)?;
        self.subscribed(c).await
    }

    fn pin_of(&self, c: &Client, machine: &Machine, folder: &str) -> Result<u64> {
        let home = real_home(machine);
        let pins = c.with(|v| v.subscription.as_ref().and_then(|s| s.pins.clone()));
        let pins = pins.with_context(|| format!("{self} isn't sent {}'s pins", machine.name()))?;
        pins.all().find(|p| relative(&p.path, &home) == folder).map(|p| p.id).with_context(|| {
            format!("{self} doesn't see {folder} pinned on {}: {}", machine.name(), pins_of(&pins, &home))
        })
    }
}

/// Whether `pins` show `edit` done, for the edits the steps make.
fn pins_show(pins: &Pins, edit: &PinEdit) -> bool {
    match edit {
        PinEdit::Pin { pin, .. } => pins.all().any(|p| p.id == *pin),
        PinEdit::Group { pin, .. } => pins.pinned.iter().any(|item| match item {
            Pinned::Group { pins, .. } => pins.iter().any(|p| p.id == *pin),
            Pinned::Pin(_) => false,
        }),
        _ => true,
    }
}

/// `machine`'s home with its symlinks followed, as the daemon resolves pins.
fn real_home(machine: &Machine) -> String {
    let home = machine.home();
    std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf()).to_string_lossy().into_owned()
}

fn relative(path: &str, home: &str) -> String {
    path.strip_prefix(home).map(|p| p.trim_start_matches('/').to_string()).unwrap_or_else(|| path.to_string())
}

/// `pins` as the story writes them: `src/api, Group [src/web, src/docs]`.
fn pins_of(pins: &Pins, home: &str) -> String {
    if pins.pinned.is_empty() {
        return "none".into();
    }
    let items: Vec<String> = pins
        .pinned
        .iter()
        .map(|item| match item {
            Pinned::Pin(p) => relative(&p.path, home),
            Pinned::Group { name, pins, .. } => {
                let inner: Vec<String> = pins.iter().map(|p| relative(&p.path, home)).collect();
                format!("{name} [{}]", inner.join(", "))
            }
        })
        .collect();
    items.join(", ")
}
