//! What a chat's cold file keeps of the devices that can't follow it: the
//! latest commits and who reported each, where each device was last let
//! in, what each last reported, and each device's re-add hold, checked as
//! it is read back.

use super::{Holds, LetIn, Reported, Unfollowable};
use crate::chat_relay::file_values::device;
use crate::wire::yori::files::m1 as wire;
use std::collections::BTreeSet;
use yori_proto::{CannotFollow, ChatDevice};

impl Unfollowable {
    /// Its cold file's part.
    pub fn to_wire(&self) -> wire::chat_relay_cold::Unfollowable {
        let as_commit = |reported: &Reported| wire::chat_relay_cold::unfollowable::Commit {
            order: reported.order,
            epoch: reported.epoch,
            by: reported.by.to_vec(),
            reporters: reported.devices.iter().map(|device| device.to_vec()).collect(),
        };
        let as_let_in = |(device, let_in): (&ChatDevice, &LetIn)| wire::chat_relay_cold::unfollowable::LetIn {
            device: device.to_vec(),
            epoch: let_in.epoch,
            welcome: let_in.welcome,
        };
        let as_report =
            |(device, (why, epoch)): (&ChatDevice, &(CannotFollow, u64))| wire::chat_relay_cold::unfollowable::Report {
                device: device.to_vec(),
                why: kind_to_wire(*why).into(),
                epoch: *epoch,
            };
        wire::chat_relay_cold::Unfollowable {
            commits: self.commits.iter().map(as_commit).collect(),
            let_in: self.let_in.iter().map(as_let_in).collect(),
            reported: self.reported.iter().map(as_report).collect(),
            holds: self.holds.to_wire(),
        }
    }

    /// What its cold file's part holds.
    pub fn from_wire(unfollowable: wire::chat_relay_cold::Unfollowable) -> Result<Unfollowable, String> {
        let wire::chat_relay_cold::Unfollowable { commits, let_in, reported, holds } = unfollowable;
        let as_let_in = |let_in: wire::chat_relay_cold::unfollowable::LetIn| {
            Ok((device(let_in.device, "let-in device")?, LetIn { epoch: let_in.epoch, welcome: let_in.welcome }))
        };
        let as_report = |report: wire::chat_relay_cold::unfollowable::Report| {
            Ok((device(report.device, "reporter")?, (kind_from_wire(report.why)?, report.epoch)))
        };
        Ok(Unfollowable {
            commits: commits.into_iter().map(commit_from_wire).collect::<Result<_, String>>()?,
            let_in: let_in.into_iter().map(as_let_in).collect::<Result<_, String>>()?,
            reported: reported.into_iter().map(as_report).collect::<Result<_, String>>()?,
            holds: Holds::from_wire(holds)?,
        })
    }
}

fn commit_from_wire(commit: wire::chat_relay_cold::unfollowable::Commit) -> Result<Reported, String> {
    let reporters = commit.reporters.into_iter().map(|key| device(key, "commit's reporter"));
    Ok(Reported {
        epoch: commit.epoch,
        order: commit.order,
        by: device(commit.by, "commit's signer")?,
        devices: reporters.collect::<Result<BTreeSet<_>, String>>()?,
    })
}

fn kind_to_wire(why: CannotFollow) -> wire::chat_relay_cold::unfollowable::report::CannotFollow {
    match why {
        CannotFollow::Commit => wire::chat_relay_cold::unfollowable::report::CannotFollow::Commit,
        CannotFollow::Missed => wire::chat_relay_cold::unfollowable::report::CannotFollow::Missed,
        CannotFollow::NoState => wire::chat_relay_cold::unfollowable::report::CannotFollow::NoState,
        CannotFollow::Welcome => wire::chat_relay_cold::unfollowable::report::CannotFollow::Welcome,
    }
}

/// A report's kind. The keeping helpers keep a report of a kind this
/// release doesn't know whole, out of what is read, so none reaches here;
/// an unspecified one is damage.
fn kind_from_wire(why: i32) -> Result<CannotFollow, String> {
    match wire::chat_relay_cold::unfollowable::report::CannotFollow::try_from(why) {
        Ok(wire::chat_relay_cold::unfollowable::report::CannotFollow::Commit) => Ok(CannotFollow::Commit),
        Ok(wire::chat_relay_cold::unfollowable::report::CannotFollow::Missed) => Ok(CannotFollow::Missed),
        Ok(wire::chat_relay_cold::unfollowable::report::CannotFollow::NoState) => Ok(CannotFollow::NoState),
        Ok(wire::chat_relay_cold::unfollowable::report::CannotFollow::Welcome) => Ok(CannotFollow::Welcome),
        Ok(wire::chat_relay_cold::unfollowable::report::CannotFollow::Unspecified) | Err(_) => {
            Err(format!("a report's kind is {why}, none known"))
        }
    }
}
