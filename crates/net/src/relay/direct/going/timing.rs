//! The timers of going direct ([`super`]).

use std::time::Duration;

/// The timers a connection goes direct by ([`yori_proto::timers`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timing {
    pub probe_every: Duration,
    pub keepalive: Duration,
    pub quiet: Duration,
    pub retry: Duration,
    pub try_least: Duration,
}

impl Timing {
    pub(crate) fn of(table: &yori_proto::timers::Table) -> Timing {
        Timing {
            probe_every: table.direct_probe_every,
            keepalive: table.direct_keepalive,
            quiet: table.direct_quiet,
            retry: table.direct_retry,
            try_least: table.direct_try_least,
        }
    }
}
