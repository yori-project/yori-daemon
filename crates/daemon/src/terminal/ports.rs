//! Its ports: the TCP ports its processes listen on, kept current while
//! its program runs ([`crate::ports`]).

use super::Terminal;
use crate::ports::{Lookups, Processes, Watch, Why};
use std::sync::Arc;
use yori_proto::Port;

impl Terminal {
    /// Keep its ports current from now on, as `processes` listen: looked
    /// up first as `first` says, then after its output and as their
    /// holders end. Not once its program has ended.
    pub(crate) fn watch_ports(&self, processes: Processes, lookups: Arc<Lookups>, first: Why) {
        let mut state = self.state.lock().unwrap();
        if state.ended.is_none() {
            state.ports_watch = Some(Watch::start(self.me.clone(), processes, lookups, first));
        }
    }

    /// The ports it is told to listen on now.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn ports(&self) -> Vec<Port> {
        self.state.lock().unwrap().ports.clone()
    }

    /// Its processes listen on `ports` now: its listing says so, if that
    /// changes it, while its program runs.
    pub(crate) fn set_ports(&self, ports: Vec<Port>) {
        let mut state = self.state.lock().unwrap();
        if state.ended.is_none() && state.ports != ports {
            state.ports = ports;
            self.publish(&state);
        }
    }
}
