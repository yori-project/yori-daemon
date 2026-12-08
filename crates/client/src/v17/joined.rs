//! Recording a machine a join reached:
//! what the home keeps of it, by the way it was reached, and the machine
//! as the home lists it then.

use super::Core;
use crate::Error;
use crate::reach::joining::JoinAt;
use yori_net::join::Joined;
use yori_proto::relay::{JoinedAt, RelayAsk};
use yori_proto::{self as proto, ClientMsg, ServerMsg};

impl Core {
    /// `MachineAdd`, for a machine just joined at `at`: it gives this home
    /// `role` in one session there, and the daemon keeps who let this home
    /// in (the letter the join's answer named). One joined at a `y1:`
    /// address is dialed through its relay from now on; one joined at an
    /// address is dialed there, and its home relay, as the join was told
    /// it, is kept off for its owner to turn on. Each in the one ask that
    /// adds it (the relay's `MachineAdd`), to a home that keeps where a join
    /// reached a machine (chat's version); an older home is asked to add it at
    /// its address alone.
    pub async fn record_joined(&self, joined: &Joined, at: &str) -> Result<crate::Machine, Error> {
        let role = match joined.role {
            yori_net::trust::TrustRole::Viewer => proto::Role::Viewer,
            yori_net::trust::TrustRole::Editor => proto::Role::Editor,
        };
        let given = proto::MemberSession { session: joined.session, name: Some(joined.session_name.clone()), role };
        let (key, name) = (*joined.key.as_bytes(), joined.machine.clone());
        let (gives, let_in_by) = (proto::Gives::Sessions(vec![given]), Some(joined.let_in_by));
        let told = joined.relay.as_ref().map(ToString::to_string);
        let at_relay = |addresses, relay, joined_at| {
            let (name, gives) = (name.clone(), gives.clone());
            move |id| {
                ClientMsg::Relay(RelayAsk::MachineAdd { id, key, name, addresses, gives, relay, let_in_by, joined_at })
            }
        };
        let added = match JoinAt::typed(at)? {
            JoinAt::Relay(by_key) => {
                self.home_keeps_relays()?;
                let relay = told.unwrap_or_else(|| by_key.relay.to_string());
                self.ask(at_relay(Vec::new(), relay, JoinedAt::Relay)).await?
            }
            JoinAt::Addresses { addresses, .. } => match told.filter(|_| self.can(crate::Feature::Chat)) {
                Some(relay) => self.ask(at_relay(addresses, relay, JoinedAt::Addresses)).await?,
                None => {
                    self.ask(move |id| ClientMsg::MachineAdd { id, key, name, addresses, gives, let_in_by }).await?
                }
            },
        };
        match added {
            ServerMsg::MachineAdded { machine, .. } => Ok(super::machines::machine(&machine)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }
}
