//! A person's client of a kind an end adds. The core's people use a protocol
//! client or the command line; another kind (the app's end's app) comes as an
//! [`AddedClient`], and the steps every person takes that it takes its own
//! way go through it. Its own steps are its end's, reaching it through
//! [`std::any::Any`].

use crate::transcript::{AppRecord, ClientKind};
use crate::{Expect, Machine, Person, Terminal};
use anyhow::Result;
use futures_util::future::BoxFuture;
use std::any::Any;

/// A pin dragged onto another: the pin of `folder` (under `machine`'s
/// home) onto the pin of `onto`, making a group of the two.
pub struct PinDrag<'a> {
    /// The machine both pins are on.
    pub machine: &'a Machine,
    /// The folder of the pin dragged.
    pub folder: &'a str,
    /// The folder of the pin it is dropped onto.
    pub onto: &'a str,
}

/// A person's client of a kind an end adds, open.
pub trait AddedClient: Any + Send + Sync {
    /// What it is, as a refusal of a step it doesn't take says it: `the app`.
    fn called(&self) -> &'static str;

    /// `p` opens the session `t` is in, attached to `t`.
    fn opens_session<'a>(&'a self, p: &'a Person, t: &'a Terminal) -> BoxFuture<'a, Result<()>>;

    /// `p` types `text` into `t`.
    fn types<'a>(&'a self, p: &'a Person, t: &'a Terminal, text: &'a str) -> BoxFuture<'a, Result<()>>;

    /// `p`, an owner, takes control of `t`.
    fn takes<'a>(&'a self, p: &'a Person, t: &'a Terminal) -> BoxFuture<'a, Result<()>>;

    /// `p` stops driving `t`.
    fn hands_back<'a>(&'a self, p: &'a Person, t: &'a Terminal) -> BoxFuture<'a, Result<()>>;

    /// `p` drives `t`.
    fn drives<'a>(&self, p: &'a Person, t: &Terminal) -> Expect<'a>;

    /// `p` is attached to `t`, and someone else (or nobody) drives.
    fn is_watching<'a>(&self, p: &'a Person, t: &Terminal) -> Expect<'a>;

    /// `p` sees `driver` driving `t`.
    fn sees_driver<'a>(&self, p: &'a Person, t: &Terminal, driver: &Person) -> Expect<'a>;

    /// `text` is on `p`'s screen of `t`.
    fn sees<'a>(&self, p: &'a Person, t: &Terminal, text: &str) -> Expect<'a>;

    /// `p` pins `folder` (under `machine`'s home) on `machine`.
    fn pins<'a>(&'a self, p: &'a Person, machine: &'a Machine, folder: &'a str) -> BoxFuture<'a, Result<()>>;

    /// `p` drags a pin onto another, as `drag` says.
    fn drags_pin_onto<'a>(&'a self, p: &'a Person, drag: PinDrag<'a>) -> BoxFuture<'a, Result<()>>;

    /// `p`, who invited `joiner`, answers their join: the six `digits`
    /// `joiner`'s `yori join` shows match, so `p` lets them in.
    fn answers_the_join<'a>(&'a self, p: &'a Person, joiner: &'a str, digits: &'a str) -> BoxFuture<'a, Result<()>>;

    /// What the report says of it: its kind, and its evidence.
    fn record(&self) -> (ClientKind, Option<AppRecord>);

    /// Close it, and wait until it has.
    fn close(&self) -> BoxFuture<'_, ()>;

    /// Kill it at once: its world was dropped unfinished.
    fn kill(&self);

    /// The run failed: keep what shows how it ended, for the report.
    fn keep_evidence(&self) -> BoxFuture<'_, ()>;
}
