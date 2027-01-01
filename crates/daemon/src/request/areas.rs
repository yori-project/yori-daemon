//! Which area a request on channel 0 belongs to: each area is offered it in
//! turn, takes its own and answers them, and passes on the rest.

mod files;
mod joining;
mod machine;
mod machines;
mod sessions;
mod terminals;
mod together;
mod trust;

use crate::Daemon;
use crate::conn::Conn;
use anyhow::Result;
use yori_proto::{ClientMsg, ServerMsg};

/// The areas of requests, in the order each is offered one.
#[derive(Clone, Copy)]
enum Area {
    Sessions,
    Terminals,
    Machine,
    Files,
    Trust,
    Machines,
    Joining,
    Together,
}

const AREAS: [Area; 8] = [
    Area::Sessions,
    Area::Terminals,
    Area::Machine,
    Area::Files,
    Area::Trust,
    Area::Machines,
    Area::Joining,
    Area::Together,
];

impl Daemon {
    /// `msg` offered to each area in turn, until one takes it.
    pub(super) async fn route(&self, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match msg {
            ClientMsg::OpenInApp { id, ask } => return answer(self.open_in_app(conn, id, ask).await),
            ClientMsg::WatchAppActions { id } => return answer(Ok(self.watch_app_actions(conn, id))),
            ClientMsg::AppBridge(b) => {
                return self.app_bridge_request(conn, b).map(|r| Routed::Answered(r.map(Box::new)));
            }
            ClientMsg::Setup { id, ask } => return answer(self.setup_request(conn, id, ask).await),
            ClientMsg::Sandbox { id, ask } => {
                return self.sandbox_request(conn, id, ask).await.map(|r| Routed::Answered(r.map(Box::new)));
            }
            _ => {}
        }
        if let ClientMsg::AgentHandover { id, ask } = msg {
            return answer(Ok(self.agent_handover(conn, id, ask).await));
        }
        let mut routed = Routed::NotMine(Box::new(msg));
        for area in AREAS {
            let Routed::NotMine(msg) = routed else { break };
            routed = self.area_request(area, conn, *msg).await?;
        }
        Ok(routed)
    }

    async fn area_request(&self, area: Area, conn: &Conn, msg: ClientMsg) -> Result<Routed> {
        match area {
            Area::Sessions => self.session_request(conn, msg).await,
            Area::Terminals => self.terminal_request(conn, msg).await,
            Area::Machine => self.machine_request(conn, msg).await,
            Area::Files => self.files_request(conn, msg).await,
            Area::Trust => self.trust_request(conn, msg).await,
            Area::Machines => self.machines_request(conn, msg).await,
            Area::Joining => self.joining_request(conn, msg).await,
            Area::Together => self.together_request(conn, msg).await,
        }
    }
}

/// What an area made of a request on channel 0, passed from area to
/// area: each message boxed, as either may be hundreds of bytes.
pub(super) enum Routed {
    /// Answered: with this reply, to send on channel 0, or none where the
    /// area answered it itself.
    Answered(Option<Box<ServerMsg>>),
    /// Not one of the area's own.
    NotMine(Box<ClientMsg>),
}

/// An area's reply to a request, to send on channel 0.
fn answer(reply: Result<ServerMsg>) -> Result<Routed> {
    reply.map(|reply| Routed::Answered(Some(Box::new(reply))))
}

/// `Done`, once what request `id` asked is done.
fn done(id: u64, asked: Result<()>) -> Result<Routed> {
    answer(asked.map(|()| ServerMsg::Done { id }))
}

/// A request whose area sent its answer itself.
fn answered_itself((): ()) -> Routed {
    Routed::Answered(None)
}

/// A request another area may take.
fn not_mine(msg: ClientMsg) -> Result<Routed> {
    Ok(Routed::NotMine(Box::new(msg)))
}
