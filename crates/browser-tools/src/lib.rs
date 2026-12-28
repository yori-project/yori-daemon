//! Pinned, manifest-checked browser tools (`node` + `chrome-devtools-mcp`)
//! so `yori browser mcp` never needs a system Node.js or `npx`.

pub mod check;
pub mod manifest;
pub mod package;
pub mod pins;
pub mod runs_here;
pub mod store;
