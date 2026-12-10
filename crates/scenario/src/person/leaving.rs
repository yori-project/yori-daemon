//! A person at the end of a run: their record for the report, hanging up,
//! waiting until they are gone, and an app person's app killed or keeping
//! evidence.

use crate::person::Person;
use crate::transcript::{ClientKind, PersonRecord};
use yori_proto::Role;

impl Person {
    pub(crate) fn record(&self) -> PersonRecord {
        let added = self.0.added.as_ref().map(|added| added.record());
        let (role, client, screens) = match (&self.0.client, &self.0.cli, &added) {
            (Some(c), ..) => {
                let c = c.get();
                (c.role, ClientKind::Protocol, c.records())
            }
            (None, Some(cli), _) => (Role::Owner, ClientKind::Cli, cli.records()),
            (None, None, Some((kind, _))) => (Role::Owner, *kind, Vec::new()),
            (None, None, None) => (Role::Owner, ClientKind::Cli, Vec::new()),
        };
        let app = added.and_then(|(_, evidence)| evidence);
        PersonRecord { name: self.0.name.clone(), machine: self.0.machine.name().into(), role, client, screens, app }
    }

    /// Hang up: close the connection, or kill their command line windows.
    /// Never panics on a lock a panicking thread left poisoned: it runs from
    /// destructors.
    pub(crate) fn leave(&self) {
        if let Some(c) = &self.0.client {
            c.get().close();
        }
        if let Some(c) = self.0.events.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            c.close();
        }
        if let Some(cli) = &self.0.cli {
            cli.close();
        }
    }

    /// After [`Person::leave`]: wait until a CLI person's processes are
    /// reaped, and an app person's app has closed.
    pub(crate) async fn gone(&self) {
        if let Some(cli) = &self.0.cli {
            cli.close_and_wait().await;
        }
        if let Some(added) = &self.0.added {
            added.close().await;
        }
    }

    /// Kill an added client (an app person's app) at once (a world dropped
    /// unfinished).
    pub(crate) fn kill_added(&self) {
        if let Some(added) = &self.0.added {
            added.kill();
        }
    }

    /// The run failed: an app person's app keeps a shot of its window
    /// and its last state for the report.
    pub(crate) async fn keep_evidence(&self) {
        if let Some(added) = &self.0.added {
            added.keep_evidence().await;
        }
    }
}
