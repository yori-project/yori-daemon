//! The usage ID and the system in major 1: an ID of another length than 16
//! bytes is read as none, never cut or padded into one nobody made, and so
//! is a system that isn't one of the three words.

use crate::m1::{Told, decode_told, encode_server};
use crate::wire::yori::client::m1 as wire;
use crate::{ServerMsg, System, UsageId};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;

fn read(frame: &[u8]) -> ServerMsg {
    match decode_told(frame) {
        Ok(Told::Message { msg, .. }) => msg,
        other => panic!("read as {other:?}"),
    }
}

/// What `report`, answering request 8, is read as.
fn read_report(report: wire::UsageIdReport) -> ServerMsg {
    let message = Some(FromDaemon::UsageId(report));
    read(&wire::FromDaemon { channel: 0, id: 8, message }.encode_to_vec())
}

#[test]
fn an_id_of_another_length_is_none() {
    for length in [0, 15, 17] {
        let report = wire::UsageIdReport { id: Some(vec![7; length]), system: Some("linux".into()) };
        let none = ServerMsg::UsageId { id: 8, usage_id: None, system: Some(System::Linux) };
        assert_eq!(read_report(report), none, "{length} bytes");
    }
}

#[test]
fn a_system_that_isnt_one_of_the_three_words_is_none_and_the_id_still_read() {
    for word in ["", "Linux", "freebsd", "linux 7.0"] {
        let report = wire::UsageIdReport { id: Some(vec![7; UsageId::BYTES]), system: Some(word.into()) };
        let id_alone = ServerMsg::UsageId { id: 8, usage_id: Some(UsageId([7; UsageId::BYTES])), system: None };
        assert_eq!(read_report(report), id_alone, "{word:?}");
    }
}

/// Each system, with an ID and without, holds its golden bytes in the folder
/// of the release that added it, and reads back as sent. No sample made from
/// the message's shape sets it, so the bytes of the release that added the
/// message stay as they are.
#[test]
fn a_usage_id_answer_with_each_system_holds_its_golden_bytes() {
    let sent: Vec<ServerMsg> = [Some(UsageId([7; UsageId::BYTES])), None]
        .into_iter()
        .flat_map(|usage_id| System::ALL.map(|system| ServerMsg::UsageId { id: 8, usage_id, system: Some(system) }))
        .collect();
    let frames: Vec<Vec<u8>> = sent.iter().map(|msg| encode_server(0, msg).expect("major 1 carries it")).collect();
    let golden = super::golden_of("0.1.31");
    let file = "daemon/UsageId-system.bin";
    golden.check(file, &super::messages::in_a_row(&frames));
    let kept: Vec<ServerMsg> = super::messages::apart(&golden.read(file)).into_iter().map(read).collect();
    assert_eq!(kept, sent);
}
