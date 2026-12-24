use super::*;
use crate::agent_handover::{Command, Fingerprint, Source, SourceAddress, Target};
use crate::m1::{Request, Told, decode_request, decode_told, encode_client, encode_server};
use prost::Message as _;

fn source() -> Source {
    Source {
        address: SourceAddress::new(7, 11, "/work/project".into()).unwrap(),
        observation: Fingerprint::read(&[23; 32]).unwrap(),
    }
}

fn destination() -> Target {
    Target { session: 12, terminal: 13, launch: Fingerprint::read(&[42; 32]).unwrap(), source: source() }
}

#[test]
fn all_handover_operations_round_trip_exactly() {
    let requests = [
        Ask::Observe(source().address),
        Ask::Start(Start {
            source: source(),
            command: Command::new("/opt/agent".into(), vec!["literal;word".into()]).unwrap(),
            cols: 80,
            rows: 24,
            keep: false,
        }),
        Ask::Paste(Paste { target: destination(), brief: ReviewedBrief::new("private\nreviewed".into()).unwrap() }),
    ];
    for ask in requests {
        let message = ClientMsg::AgentHandover { id: 91, ask };
        let bytes = encode_client(0, &message).unwrap();
        assert!(matches!(decode_request(&bytes).unwrap(), Request::Message { msg: read, .. } if read == message));
    }
    for reply in [
        Reply::Source(source()),
        Reply::Started(destination()),
        Reply::Pasted { bytes_written: 12 },
        Reply::Refused(crate::agent_handover::Refusal::Shared),
        Reply::Incomplete { bytes_written: Some(0) },
        Reply::Incomplete { bytes_written: None },
    ] {
        let message = ServerMsg::AgentHandover { id: 91, reply };
        let bytes = encode_server(0, &message).unwrap();
        assert!(matches!(decode_told(&bytes).unwrap(), Told::Message { msg: read, .. } if read == message));
    }
}

#[test]
fn malformed_briefs_are_refused_without_echoing_content() {
    for brief in ["sensitive\rpayload".to_string(), "sensitive\x1b[201~payload".into(), "x".repeat(65537)] {
        let paste = wire::PasteHandover { target: Some(wire_target(&destination())), brief };
        let error = paste_of(paste).unwrap_err();
        assert_eq!(format!("{error:#}"), "invalid checked handover request");
    }
}

#[test]
fn malformed_identity_is_not_accepted_as_an_observation() {
    for length in [0, 31, 33] {
        let mut observed = wire_source(&source());
        observed.observation = vec![0; length];
        assert!(values::source(observed).is_err());
    }
    let mut observed = wire_source(&source());
    observed.source.as_mut().unwrap().terminal = 0;
    assert!(values::source(observed).is_err());
    let mut observed = wire_source(&source());
    observed.source.as_mut().unwrap().folder = vec![255];
    assert_eq!(values::source(observed).unwrap_err().to_string(), "invalid checked handover request");
}

#[test]
fn raw_and_validated_brief_diagnostics_are_redacted() {
    let raw = wire::PasteHandover { target: None, brief: "private reviewed brief".into() };
    assert_eq!(format!("{raw:?}"), "PasteHandover([redacted])");
    let paste = Paste { target: destination(), brief: ReviewedBrief::new("private reviewed brief".into()).unwrap() };
    let request = ClientMsg::AgentHandover { id: 91, ask: Ask::Paste(paste) };
    assert!(!format!("{request:?}").contains("private reviewed brief"));
}

#[test]
fn unknown_refusals_and_oversized_receipts_never_become_success() {
    for number in [i32::MIN, -1, 0, 15, i32::MAX] {
        assert_eq!(values::refusal(number), crate::agent_handover::Refusal::InvalidRequest);
    }
    assert!(receipt(65537).is_err());
    let malformed = wire::ToDaemon {
        channel: 0,
        id: 91,
        message: Some(To::ObserveHandoverSource(wire::ObserveHandoverSource { source: None })),
    }
    .encode_to_vec();
    assert!(!matches!(decode_request(&malformed), Ok(Request::Message { .. })));
}
