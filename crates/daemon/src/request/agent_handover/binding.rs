use crate::holder::program::source::ProcessSnapshot;
use crate::request::checked_source::CheckedSource;
use sha2::{Digest as _, Sha256};
use yori_proto::agent_handover::{Fingerprint, SourceAddress};

pub(super) struct Observation<'a> {
    pub(super) epoch: u64,
    pub(super) caller: u64,
    pub(super) checked: &'a CheckedSource,
    pub(super) address: &'a SourceAddress,
    pub(super) process: &'a ProcessSnapshot,
    pub(super) directory: (u64, u64),
}

/// Canonical, domain-separated equality binding; authority is checked separately.
pub(super) fn observation(facts: Observation<'_>) -> Fingerprint {
    let mut digest = Sha256::new();
    digest.update(b"yori.checked-agent-handover.source.v1\0");
    let terminal = facts.checked.terminal();
    for number in [
        facts.epoch,
        u64::from(std::process::id()),
        facts.caller,
        facts.address.session(),
        facts.address.terminal(),
        terminal.link().hello.instance,
        terminal.holder_id(),
        u64::from(facts.process.session),
        facts.process.session_started,
        u64::from(facts.process.group),
        facts.process.started,
        facts.directory.0,
        facts.directory.1,
    ] {
        digest.update(number.to_be_bytes());
    }
    digest.update(facts.checked.token_hash().0);
    digest.update(facts.process.image);
    let folder = facts.address.folder().as_bytes();
    digest.update((folder.len() as u64).to_be_bytes());
    digest.update(folder);
    Fingerprint::read(&digest.finalize()).expect("SHA-256 has the protocol fingerprint length")
}
