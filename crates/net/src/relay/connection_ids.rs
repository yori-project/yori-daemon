//! The configuration of an endpoint that reaches a relay, whose connection
//! ids are the relay protocol's ([`ConnectionIds`]).

use yori_relay_protocol::connection_ids::ConnectionIds;

/// The configuration of an endpoint that reaches a relay:
/// [`crate::quic::going_direct::endpoint_config`], its ids
/// [`ConnectionIds`], as [`super::sent_from::SentFrom`] reads them.
pub(crate) fn endpoint_config() -> quinn::EndpointConfig {
    let mut config = crate::quic::going_direct::endpoint_config();
    config.cid_generator(|| Box::new(ConnectionIds));
    config
}
