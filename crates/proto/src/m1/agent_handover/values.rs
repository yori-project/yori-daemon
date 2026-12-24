use crate::agent_handover::{Fingerprint, Refusal, Source, SourceAddress, Target};
use crate::wire::yori::client::m1 as wire;
use anyhow::{Result, anyhow, ensure};

pub(super) fn failure() -> anyhow::Error {
    anyhow!("invalid checked handover request")
}

pub(super) fn required<Value>(value: Option<Value>) -> Result<Value> {
    value.ok_or_else(failure)
}

pub(super) fn fingerprint(bytes: Vec<u8>) -> Result<Fingerprint> {
    Fingerprint::read(&bytes).map_err(|_| failure())
}

pub(super) fn address(address: wire::HandoverSourceAddress) -> Result<SourceAddress> {
    let folder = String::from_utf8(address.folder).map_err(|_| failure())?;
    SourceAddress::new(address.session, address.terminal, folder).map_err(|_| failure())
}

pub(super) fn source(source: wire::HandoverSource) -> Result<Source> {
    Ok(Source { address: address(required(source.source)?)?, observation: fingerprint(source.observation)? })
}

pub(super) fn target(target: wire::HandoverTarget) -> Result<Target> {
    ensure!(target.session != 0 && target.terminal != 0, "invalid checked handover target");
    Ok(Target {
        session: target.session,
        terminal: target.terminal,
        launch: fingerprint(target.launch)?,
        source: source(required(target.source)?)?,
    })
}

pub(super) fn wire_address(address: &SourceAddress) -> wire::HandoverSourceAddress {
    wire::HandoverSourceAddress {
        session: address.session(),
        terminal: address.terminal(),
        folder: address.folder().as_bytes().to_vec(),
    }
}

pub(super) fn wire_source(source: &Source) -> wire::HandoverSource {
    wire::HandoverSource {
        source: Some(wire_address(&source.address)),
        observation: source.observation.bytes().to_vec(),
    }
}

pub(super) fn wire_target(target: &Target) -> wire::HandoverTarget {
    wire::HandoverTarget {
        session: target.session,
        terminal: target.terminal,
        launch: target.launch.bytes().to_vec(),
        source: Some(wire_source(&target.source)),
    }
}

pub(super) fn refusal(reason: i32) -> Refusal {
    Refusal::from_code(reason)
}
