//! How a machine's last update went.

use serde::{Deserialize, Serialize};

/// How a machine's last `Update` went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReport {
    /// The version asked for (`None`: the latest).
    pub asked: Option<String>,
    /// When it started, in seconds since 1970.
    pub started: u64,
    /// How it ended; `None` while it runs.
    pub ended: Option<UpdateEnd>,
}

/// How an update ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateEnd {
    /// Installed and restarted onto: the version it installed
    /// (`0.2.0+a1b2c3d`), or the one it was already.
    Updated { version: String },
    /// Nothing was installed, and why (a bad signature, no such release,
    /// a daemon that wouldn't hand over). The old build keeps running.
    Failed { why: String },
}
