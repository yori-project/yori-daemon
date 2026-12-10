//! This home's side of its chats for one step: its
//! chat key, made when a client first opens chat and bound once by the
//! home's device key, and the chat crate's stores as files of the chat
//! folder. The key lives in `key` (0600): the 32 bytes it is made from,
//! then its binding.

use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat::chat_state::{CHATS, ChatStates};
use crate::session_chat::folder::chat::key_packages::KeyPackages;
use crate::session_chat::folder::chat::sent_counters::SentCounterFiles;
use crate::session_chat::folder::chat_folder::{Locked, unhex};
use crate::session_chat::folder::kept_chat::given_up::InChat;
use crate::session_chat::folder::kept_chat::unsent::{self, GivenUp};
use crate::session_chat::folder::sessions::session_files::every_session;
use std::path::Path;
use std::sync::Arc;
use yori_chat::{Chat, ChatKey, Clock, Device, Home, Joined, SECRET_LEN, Stores};
use yori_net::{DeviceKey, Secret};

const KEY_FILE: &str = "key";

pub(crate) type ChatHome = Home<ChatStates, KeyPackages, SentCounterFiles>;
pub(crate) type OpenChat = Chat<ChatStates, KeyPackages, SentCounterFiles>;
pub(crate) type JoinedChat = Joined<ChatStates, KeyPackages, SentCounterFiles>;

/// The stores a home's chats keep their state in: files of the locked
/// folder.
pub(crate) type FolderStores = Stores<ChatStates, KeyPackages, SentCounterFiles>;

/// The home at `home`, working the locked folder through `stores`.
pub(crate) fn chat_home(
    locked: &Arc<Locked>,
    home: &Path,
    stores: FolderStores,
    clock: Arc<dyn Clock>,
) -> Result<ChatHome, Failure> {
    let device_key = yori_net::key::load(home).map_err(|e| Failure::Folder(format!("{e:#}")))?;
    let (key, device) = chat_key(locked, &device_key, &stores.groups)?;
    Home::new(key, device, stores, clock).map_err(chat_failed)
}

/// The home's chat key and its binding: the one kept, or a new one when
/// there is none or the one kept was bound by a device key the home no
/// longer has (`yori key --new`: this home is another device now, and
/// nothing made as the old one is of use to it).
fn chat_key(locked: &Arc<Locked>, device_key: &DeviceKey, states: &ChatStates) -> Result<(ChatKey, Device), Failure> {
    if let Some(bytes) = locked.read(KEY_FILE.as_ref())? {
        let (key, device) = read_key(&bytes)?;
        if *device.device() == device_key.public() {
            return Ok((key, device));
        }
        forget_old_device(locked, states)?;
    }
    let key = ChatKey::generate().map_err(chat_failed)?;
    let device = key.bind(device_key);
    locked.write(KEY_FILE.as_ref(), &key_file(&key, &device))?;
    Ok((key, device))
}

/// The key file's bytes: the 32 bytes `key` is made from, then `device`,
/// its binding. Wiped from memory when dropped.
fn key_file(key: &ChatKey, device: &Device) -> zeroize::Zeroizing<Vec<u8>> {
    zeroize::Zeroizing::new([&key.secret().expose()[..], &device.to_bytes()].concat())
}

/// Deletes what the home's old device held in its chats: their state, the
/// history it was gathering and its key packages. What it kept of them,
/// and its sent counters, stay, and what each set aside is kept first as
/// maybe not sent (it may have missed items since it last took one). A
/// later release's state is left as it is: that chat's own steps say a
/// later release wrote it, and every other chat goes on.
fn forget_old_device(locked: &Arc<Locked>, states: &ChatStates) -> Result<(), Failure> {
    KeyPackages::new(locked.clone()).delete_all()?;
    for session in every_session(locked)? {
        let Some(chat) = session.files.held_chat(locked)? else { continue };
        if states.is_newer(&chat)? {
            continue;
        }
        unsent::give_up(locked, states, InChat { files: &session.files, chat: &chat }, GivenUp::MaybeSent)?;
    }
    for chat in locked.names(CHATS.as_ref())? {
        let Some(id) = unhex(&chat) else { continue };
        if !states.is_newer(&id)? {
            states.delete(&id)?;
        }
    }
    Ok(())
}

fn read_key(bytes: &[u8]) -> Result<(ChatKey, Device), Failure> {
    let unreadable = || Failure::Folder("the chat key can't be read".into());
    let (secret, binding) = bytes.split_at_checked(SECRET_LEN).ok_or_else(unreadable)?;
    let secret = <[u8; SECRET_LEN]>::try_from(secret).map_err(|_| unreadable())?;
    let key = ChatKey::from_secret(&Secret::new(secret)).map_err(|_| unreadable())?;
    let device = Device::from_bytes(binding).map_err(|_| unreadable())?;
    if *device.chat_key() != key.public() {
        return Err(Failure::Folder("the chat key kept isn't the one its binding names".into()));
    }
    Ok((key, device))
}

/// `bytes` as a device key, which a chat names devices by.
pub(crate) fn device_key(bytes: [u8; 32]) -> Result<yori_net::PublicKey, Failure> {
    yori_net::PublicKey::from_bytes(bytes).map_err(|e| Failure::Chat(format!("{e:#}")))
}

#[cfg(test)]
mod as_is;

/// A chat step that failed beneath, in the chat crate's words (which
/// never hold a secret or what anyone wrote).
pub(crate) fn chat_failed(error: yori_chat::Error) -> Failure {
    Failure::Chat(error.to_string())
}
