//! Passing a chat's history on to a newcomer: sealed to
//! the newcomer's leaf key alone, in signed pieces of a bounded size.

use crate::chat::Chat;
use crate::error::{Error, Failure, Refusal, failed, mls_failed};
use crate::history::History;
use crate::message::ChatMessage;
use crate::piece::{self, Place, Sealing};
use crate::roster;
use crate::store::SentCounters;
use mls_rs::crypto::HpkeCiphertext;
use mls_rs::mls_rs_codec::{MlsDecode as _, MlsEncode as _};
use mls_rs::{GroupStateStorage, KeyPackageStorage};
use yori_net::PublicKey;

/// What separates a sealed piece of history from every other use of a
/// device's leaf key: a component id of this crate's own.
const HISTORY_COMPONENT: u32 = 0x00F0_0001;

impl<G, K, N> Chat<G, K, N>
where
    G: GroupStateStorage + Clone,
    K: KeyPackageStorage + Clone,
    N: SentCounters + Clone,
{
    /// `messages`, in the order given, for `newcomer` alone: at least
    /// one piece, each of a bounded size, signed by this home's chat key
    /// with its number and how many there are, and sealed so that no
    /// other device in the chat can open it, nor the relay. Only once
    /// the commit that added the newcomer has been applied here.
    pub fn seal_history(&self, newcomer: &PublicKey, messages: &[ChatMessage]) -> Result<Vec<Vec<u8>>, Error> {
        self.usable()?;
        let leaf = roster::index_of(&self.group.roster(), newcomer)?;
        let bodies = piece::bodies(messages);
        let total = u16::try_from(bodies.len()).map_err(|_| Error::Failed(Failure::HistoryTooLong))?;
        let sealing = Sealing { chat: &self.id, sealer: &self.home.device, newcomer };
        let seal = |(index, body): (u16, &Vec<u8>)| {
            let place = Place { epoch: self.epoch(), index, total };
            let plain = piece::signed(&sealing, self.home.key.keypair(), place, body);
            let sealed = self
                .group
                .safe_encrypt_with_context_to_recipient(leaf, HISTORY_COMPONENT, self.id.as_bytes(), None, &plain)
                .map_err(failed)?;
            sealed.mls_encode_to_vec().map_err(mls_failed)
        };
        (0..total).zip(&bodies).map(seal).collect()
    }

    /// Opens one piece of history sealed to this device and adds it to
    /// `history`, giving its number. Refused unless the device `history`
    /// expects sealed and signed it for this device, it is in the chat,
    /// the piece wasn't taken before and fits the others, and every
    /// message in it was signed by its sender's chat key. Open every
    /// piece before this device's first commit, which replaces the key
    /// they were sealed to. What a complete history proves and what it
    /// doesn't is said in [`crate::History`].
    pub fn open_history(&self, history: &mut History, piece: &[u8]) -> Result<u16, Error> {
        self.usable()?;
        let sealed = HpkeCiphertext::mls_decode(&mut &*piece).map_err(|_| Refusal::Malformed)?;
        let plain = self
            .group
            .safe_decrypt_with_context_for_current_member(HISTORY_COMPONENT, self.id.as_bytes(), None, sealed)
            .map_err(|_| Refusal::Unreadable)?;
        let in_chat = self.devices()?;
        let piece = piece::read(&self.id, self.home.device.device(), &in_chat, &plain)?;
        let index = piece.place.index;
        if piece.place.epoch > self.epoch() {
            return Err(Refusal::PieceMisplaced.into());
        }
        history.take(piece, &in_chat)?;
        Ok(index)
    }
}
