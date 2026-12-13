//! The machines nearby a watch tells of, and the latest release its daemon
//! tells.

use super::super::view::View;
use yori_proto::ServerMsg;

impl View {
    /// A machine nearby found or gone, the watch ended, or the latest
    /// release told.
    pub(super) fn nearby_told(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::NearbyFound(found) => {
                self.nearby.retain(|m| m.fingerprint != found.fingerprint);
                self.nearby.push(found);
            }
            ServerMsg::NearbyGone { fingerprint } => self.nearby.retain(|m| m.fingerprint != fingerprint),
            ServerMsg::NearbyEnded { .. } => self.nearby.clear(),
            ServerMsg::Release { latest } => self.release = Some(latest),
            _ => unreachable!("only the machines nearby and the latest release are told here"),
        }
    }
}
