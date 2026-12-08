//! Agents: what their programs report about themselves (agents.md).

mod helper_programs;
mod status;
mod typing;
mod waiting;

pub(super) use helper_programs::AN_AGENTS_HELPERS_BELONG_TO_IT_AND_END_WITH_IT;
pub(super) use status::THE_DAEMON_KEEPS_AN_AGENTS_STATUS;
pub(super) use typing::AN_AGENT_TYPES_ONLY_BETWEEN_PEOPLES_KEYS_AND_NEVER_TAKES_A_TERMINAL;
pub(super) use waiting::YORI_WAIT_RETURNS_WHEN_THE_TURN_OWED_HAS_ENDED;
