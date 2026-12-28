//! The one rule for installing Yori: when an install is a **trial
//! install**, and whether a trial's folders keep clear of the person's
//! real ones.
//!
//! An install is a trial when `HOME` isn't the real home (the user
//! database's) or isn't an absolute folder, the install folder isn't
//! `HOME/.local/bin` (for `Yori.app` with its own `yori` inside, `/Applications`
//! or `HOME/Applications`), or `YORI_HOME` is set and isn't `HOME/.yori`. A trial
//! must name each folder its program says a trial must, and none of its
//! folders may be at or inside a real default folder (under the real home,
//! or under `HOME`, which may be someone's real home), nor be or hold the
//! real home, nor hold `HOME` (nor be it, unless this user owns it).
//! Folders are compared by what they are (device and inode), not by how
//! they are written. A relative folder, or one a program refuses empty, is
//! refused in a real install too.
//!
//! Every program that installs Yori asks [`check::check`] with its own
//! folders as data ([`folder::Folder`]): `yori` its home, the app its own.
//! `yori` updating the `Yori.app` it is inside asks [`check::check_app`].

pub mod check;
pub mod folder;
mod homes;
mod installed;
mod location;
pub mod real_home;
pub mod refusal;
mod trial;

/// Where Yori's home is under `HOME` when `YORI_HOME` isn't set.
pub const YORI_HOME_DEFAULT: &str = ".yori";

/// Where an install puts `yori` under `HOME` when given no other folder.
pub const INSTALL_FOLDER_DEFAULT: &str = ".local/bin";
