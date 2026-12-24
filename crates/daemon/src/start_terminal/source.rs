use crate::Daemon;
use crate::request::agent_handover::HandoverSource;
use crate::request::checked_source::CheckedSource;
use crate::request::forking::ForkSource;
use anyhow::Result;

pub(crate) enum StartSource {
    Fork(ForkSource),
    Handover(HandoverSource),
}

impl StartSource {
    pub(crate) fn holder_checks(&self) -> Result<yori_proto::holder::checked::CheckedSpawn> {
        match self {
            Self::Fork(source) => source.holder_checks(),
            Self::Handover(source) => source.holder_checks(),
        }
    }

    pub(crate) async fn recheck(&self, daemon: &Daemon) -> Result<()> {
        match self {
            Self::Fork(source) => source.recheck(daemon).await,
            Self::Handover(source) => source.recheck(daemon).await,
        }
    }

    pub(crate) fn checked(&self) -> &CheckedSource {
        match self {
            Self::Fork(source) => source.checked(),
            Self::Handover(source) => source.checked(),
        }
    }
}
