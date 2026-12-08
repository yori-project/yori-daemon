//! Refusals logged once a minute for each kind, with a count.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often the same kind of refusal is logged, with a count: a flood can't
/// fill the disk.
pub(super) const SAY_EVERY: Duration = Duration::from_secs(60);

/// Logs each kind of refusal once a minute, with how many there were: a flood
/// of them can't fill the disk.
pub struct Said {
    pub(super) log: Arc<dyn Fn(String) + Send + Sync>,
    pub(super) last: Mutex<BTreeMap<&'static str, (Option<Instant>, u64)>>,
}

impl Said {
    /// Refusals said through `log`.
    pub fn new(log: Arc<dyn Fn(String) + Send + Sync>) -> Said {
        Said { log, last: Mutex::new(BTreeMap::new()) }
    }

    /// One more of `kind`: said now if none was said for a minute.
    pub fn note(&self, kind: &'static str, what: impl FnOnce() -> String) {
        let now = Instant::now();
        let say = {
            let mut last = self.last.lock().unwrap();
            let entry = last.entry(kind).or_insert((None, 0));
            entry.1 += 1;
            if entry.0.is_none_or(|at| now.duration_since(at) >= SAY_EVERY) {
                let count = entry.1;
                *entry = (Some(now), 0);
                Some(count)
            } else {
                None
            }
        };
        if let Some(count) = say {
            let more = if count > 1 { format!(" ({count} since this was last said)") } else { String::new() };
            (self.log)(format!("{}{more}", what()));
        }
    }
}
