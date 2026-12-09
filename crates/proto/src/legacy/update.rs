//! How a machine's last update went.
//!
//! Frozen as 0.1.1 has it ([`crate::legacy`]).

use serde::{Deserialize, Serialize};

/// How a machine's last `Update` went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReport {
    pub asked: Option<String>,
    pub started: u64,
    pub ended: Option<UpdateEnd>,
}

/// How an update ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateEnd {
    Updated { version: String },
    Failed { why: String },
}
