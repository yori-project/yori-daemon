//! For tests: the level of each event logged while a piece of code runs,
//! so a test sees what is logged and how often.

use std::sync::{Arc, Mutex};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata};

/// The level of each event `run` logged, in order.
pub(super) fn levels_logged(run: impl FnOnce()) -> Vec<Level> {
    let levels = Levels::default();
    tracing::subscriber::with_default(levels.clone(), run);
    levels.0.lock().unwrap().clone()
}

/// The level of each event logged while it is the default.
#[derive(Clone, Default)]
struct Levels(Arc<Mutex<Vec<Level>>>);

impl tracing::Subscriber for Levels {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        self.0.lock().unwrap().push(*event.metadata().level());
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}
