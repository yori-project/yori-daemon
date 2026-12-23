//! The usage ID in major 1: one of another length than 16 bytes is read as
//! none, never cut or padded into one nobody made.

use crate::ServerMsg;
use crate::m1::{Told, decode_told};
use crate::wire::yori::client::m1 as wire;
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;

#[test]
fn an_id_of_another_length_is_none() {
    for length in [0, 15, 17] {
        let message = FromDaemon::UsageId(wire::UsageIdReport { id: Some(vec![7; length]) });
        let frame = wire::FromDaemon { channel: 0, id: 8, message: Some(message) }.encode_to_vec();
        let Told::Message { msg, .. } = decode_told(&frame).unwrap() else { panic!("{length} bytes: not read") };
        assert_eq!(msg, ServerMsg::UsageId { id: 8, usage_id: None }, "{length} bytes");
    }
}
