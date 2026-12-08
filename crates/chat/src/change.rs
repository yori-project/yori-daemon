//! Changing who is in a chat: a device builds a commit,
//! the relay orders it, and it happens when the relay hands it back
//! ([`crate::receive`]). One commit moves the chat one epoch on, and only
//! the first commit of an epoch is ordered.

use crate::chat::Chat;
use crate::error::{Error, Refusal, failed, refused};
use crate::outcome::{self, Proposal};
use crate::roster;
use crate::store::SentCounters;
use mls_rs::group::CommitOutput;
use mls_rs::{GroupStateStorage, KeyPackageStorage, MlsMessage};
use yori_net::PublicKey;

/// A commit this device built. It is not applied yet: send `commit` to
/// the relay, and take it back from there ([`Chat::receive`]). If
/// another device's commit comes back first, this one is dropped and the
/// change is built again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// For the relay to order, then for every device in the chat.
    pub commit: Vec<u8>,
    /// For the device this commit adds, once the relay ordered the
    /// commit.
    pub welcome: Option<Vec<u8>>,
    /// Proposals that were waiting and that the commit leaves out,
    /// because the rules don't allow them: a relay's add, for one.
    pub left_out: Vec<Proposal>,
}

impl<G, K, N> Chat<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
    N: SentCounters + Clone,
{
    /// A commit that adds the device whose key package this is, if it is
    /// the device `let_in`: the key this home's client let in, never one
    /// taken on a relay's word. Proposals that wait go with it.
    pub fn add(&mut self, key_package: &[u8], let_in: &PublicKey) -> Result<Change, Error> {
        self.usable()?;
        let package = MlsMessage::from_bytes(key_package).map_err(|_| Refusal::Malformed)?;
        let identity = package.as_key_package().ok_or(Refusal::Malformed)?.signing_identity();
        if roster::device_of(identity)?.device() != let_in {
            return Err(Refusal::NotTheDeviceLetIn.into());
        }
        let now = self.now().mls();
        let builder = self.group.commit_builder().add_member(package).map_err(refused)?;
        let output = builder.commit_time(now).build().map_err(refused)?;
        self.keep_waiting(output)
    }

    /// A commit that removes the device with this device key. Proposals
    /// that wait go with it.
    pub fn remove(&mut self, device: &PublicKey) -> Result<Change, Error> {
        self.usable()?;
        let index = roster::index_of(&self.group.roster(), device)?;
        let now = self.now().mls();
        let builder = self.group.commit_builder().remove_member(index).map_err(failed)?;
        let output = builder.commit_time(now).build().map_err(failed)?;
        self.keep_waiting(output)
    }

    /// A commit of the proposals that wait, such as a removal the relay
    /// asked for: what to do on [`Error::CommitRequired`], and as soon as
    /// a proposal is taken. With none waiting it only renews this
    /// device's keys.
    pub fn commit(&mut self) -> Result<Change, Error> {
        self.usable()?;
        let now = self.now().mls();
        let output = self.group.commit_builder().commit_time(now).build().map_err(failed)?;
        self.keep_waiting(output)
    }

    /// Gives up the commit that waits, when the relay refused it for
    /// good. (One that lost its epoch to another's commit is dropped by
    /// taking that commit.)
    pub fn withdraw(&mut self) -> Result<(), Error> {
        self.usable()?;
        self.group.clear_pending_commit();
        self.write()
    }

    /// The commit as it leaves, once the state that waits for it is in
    /// the store.
    fn keep_waiting(&mut self, output: CommitOutput) -> Result<Change, Error> {
        let change = self.change(&output);
        if change.is_err() {
            self.group.clear_pending_commit();
        }
        self.write()?;
        change
    }

    fn change(&self, output: &CommitOutput) -> Result<Change, Error> {
        let welcome = output.welcome_messages.first().map(|welcome| welcome.to_bytes()).transpose();
        Ok(Change {
            commit: output.commit_message.to_bytes().map_err(failed)?,
            welcome: welcome.map_err(failed)?,
            left_out: outcome::proposals(&output.unused_proposals, &self.group.roster())?,
        })
    }
}
