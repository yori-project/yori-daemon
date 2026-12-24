use crate::{ClientMsg, ServerMsg, agent_handover::*};

fn source() -> Source {
    Source {
        address: SourceAddress::new(21, 22, "/work".into()).unwrap(),
        observation: Fingerprint::read(&[1; 32]).unwrap(),
    }
}

fn target() -> Target {
    Target { session: 31, terminal: 32, launch: Fingerprint::read(&[2; 32]).unwrap(), source: source() }
}

pub(super) fn requests() -> Vec<ClientMsg> {
    [
        Ask::Observe(source().address),
        Ask::Start(Start {
            source: source(),
            command: Command::new("/usr/bin/agent".into(), vec!["--interactive".into()]).unwrap(),
            cols: 80,
            rows: 24,
            keep: true,
        }),
        Ask::Paste(Paste { target: target(), brief: ReviewedBrief::new("reviewed λ\nnext step".into()).unwrap() }),
    ]
    .into_iter()
    .map(|ask| ClientMsg::AgentHandover { id: 9, ask })
    .collect()
}

pub(super) fn replies() -> Vec<ServerMsg> {
    let mut replies = vec![
        Reply::Source(source()),
        Reply::Started(target()),
        Reply::StartUncertain,
        Reply::Pasted { bytes_written: 20 },
        Reply::Incomplete { bytes_written: None },
        Reply::Incomplete { bytes_written: Some(7) },
    ];
    replies.extend((1..=14).map(|code| Reply::Refused(Refusal::from_code(code))));
    replies.into_iter().map(|reply| ServerMsg::AgentHandover { id: 9, reply }).collect()
}
