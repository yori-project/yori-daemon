//! A terminal's channel besides control, each way: input, the window's
//! size, credit and closing up; output, screens, history, the agent's
//! status and the terminal's end down.

use super::areas::{Area, Taken};
use super::checked::u16_of;
use super::listing::{agent_needs_of, agent_state_of, wire_agent_needs, wire_agent_state};
use crate::wire::yori::client::m1 as wire;
use crate::{AgentStatus, ClientMsg, InputMode, ServerMsg};
use bytes::Bytes;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Input", "Resize", "Credit", "Close", "Looking", "Seen"],
        to_clients: &[
            "Output",
            "Screen",
            "ScreenApproximate",
            "Exited",
            "Lost",
            "Closed",
            "History",
            "AgentStatus",
            "InputMode",
        ],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Input(i) => Ok(ClientMsg::Input(Bytes::from(i.bytes))),
        ToDaemon::Resize(r) => {
            u16_of("cols", r.cols).and_then(|cols| Ok(ClientMsg::Resize { id, cols, rows: u16_of("rows", r.rows)? }))
        }
        ToDaemon::Credit(c) => Ok(ClientMsg::Credit { bytes: c.bytes }),
        ToDaemon::Close(_) => Ok(ClientMsg::Close),
        ToDaemon::Looking(l) => Ok(ClientMsg::Looking { looking: l.looking }),
        ToDaemon::Seen(s) => Ok(ClientMsg::Seen { turn: s.turn }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Input(bytes) => ToDaemon::Input(wire::Input { bytes: bytes.to_vec() }),
        ClientMsg::Resize { cols, rows, .. } => {
            ToDaemon::Resize(wire::Resize { cols: (*cols).into(), rows: (*rows).into() })
        }
        ClientMsg::Credit { bytes } => ToDaemon::Credit(wire::Credit { bytes: *bytes }),
        ClientMsg::Close => ToDaemon::Close(wire::Close {}),
        ClientMsg::Looking { looking } => ToDaemon::Looking(wire::Looking { looking: *looking }),
        ClientMsg::Seen { turn } => ToDaemon::Seen(wire::Seen { turn: *turn }),
        _ => return None,
    })
}

fn told(_: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Output(o) => ServerMsg::Output(Bytes::from(o.bytes)),
        FromDaemon::Screen(s) => ServerMsg::Screen(Bytes::from(s.bytes)),
        FromDaemon::ScreenApproximate(_) => ServerMsg::ScreenApproximate,
        FromDaemon::Exited(e) => ServerMsg::Exited { code: e.code },
        FromDaemon::Lost(_) => ServerMsg::Lost,
        FromDaemon::Closed(_) => ServerMsg::Closed,
        FromDaemon::History(h) => ServerMsg::History { bytes: Bytes::from(h.bytes), last: h.last },
        FromDaemon::AgentStatus(a) => ServerMsg::AgentStatus(agent_status_of(a)),
        FromDaemon::InputMode(m) => ServerMsg::InputMode(input_mode_of(m.mode)),
        other => return Taken::Not(other),
    };
    Taken::Mine(Ok(read))
}

fn input_mode_of(mode: i32) -> InputMode {
    match wire::InputMode::try_from(mode) {
        Ok(wire::InputMode::LineEcho) => InputMode::LineEcho,
        Ok(wire::InputMode::NoEcho) => InputMode::NoEcho,
        Ok(wire::InputMode::Raw | wire::InputMode::Unspecified) | Err(_) => InputMode::Raw,
    }
}

fn wire_input_mode(mode: InputMode) -> wire::InputMode {
    match mode {
        InputMode::Raw => wire::InputMode::Raw,
        InputMode::LineEcho => wire::InputMode::LineEcho,
        InputMode::NoEcho => wire::InputMode::NoEcho,
    }
}

/// An agent's status: a state or a need this build doesn't know (a later
/// release's) reads as none.
fn agent_status_of(a: wire::AgentStatus) -> AgentStatus {
    AgentStatus {
        state: a.state.and_then(agent_state_of),
        needs: a.needs.and_then(agent_needs_of),
        app: a.app,
        turn: a.turn,
        live: a.live,
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Output(bytes) => FromDaemon::Output(wire::Output { bytes: bytes.to_vec() }),
        ServerMsg::Screen(bytes) => FromDaemon::Screen(wire::Screen { bytes: bytes.to_vec() }),
        ServerMsg::ScreenApproximate => FromDaemon::ScreenApproximate(wire::ScreenApproximate {}),
        ServerMsg::Exited { code } => FromDaemon::Exited(wire::Exited { code: *code }),
        ServerMsg::Lost => FromDaemon::Lost(wire::Lost {}),
        ServerMsg::Closed => FromDaemon::Closed(wire::Closed {}),
        ServerMsg::History { bytes, last } => FromDaemon::History(wire::History { bytes: bytes.to_vec(), last: *last }),
        ServerMsg::AgentStatus(a) => FromDaemon::AgentStatus(wire::AgentStatus {
            state: a.state.map(|s| wire_agent_state(s).into()),
            needs: a.needs.map(|n| wire_agent_needs(n).into()),
            app: a.app.clone(),
            turn: a.turn,
            live: a.live,
        }),
        ServerMsg::InputMode(mode) => {
            FromDaemon::InputMode(wire::InputModeChanged { mode: wire_input_mode(*mode).into() })
        }
        _ => return None,
    })
}
