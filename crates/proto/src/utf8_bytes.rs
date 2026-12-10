//! Text that is `bytes` on the wire: a path, a working folder, a program's
//! arguments, an environment variable, a folder entry's name, a file
//! edit's text. None of them need be UTF-8, so every protocol and file of
//! the flow carries them as bytes; Yori's own types hold them as text, so
//! this release refuses a message holding one that isn't. The client's and
//! the holder's messages each call these where the value arrives, and none
//! says the rule again. Said back, each is its text's UTF-8 bytes. (The
//! daemon's files hold a path the daemon keeps as a path as its bytes, and
//! mark one it holds as text `(yori.text)`: the keeping helpers keep an
//! item holding one that isn't UTF-8 whole.)

use anyhow::{Context as _, Result};

/// `bytes`, the field `name`, as the text Yori's own types hold: bytes
/// that aren't UTF-8 refuse it, naming it.
pub fn text_of_bytes(name: &str, bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).ok().with_context(|| format!("{name} isn't UTF-8"))
}

/// [`text_of_bytes`] for a field that may be none.
pub fn maybe_text_of_bytes(name: &str, bytes: Option<Vec<u8>>) -> Result<Option<String>> {
    bytes.map(|b| text_of_bytes(name, b)).transpose()
}

/// [`text_of_bytes`] for each of a repeated field's values, a program's
/// arguments: one that isn't UTF-8 refuses them all.
pub fn texts_of_bytes(name: &str, values: Vec<Vec<u8>>) -> Result<Vec<String>> {
    values.into_iter().map(|b| text_of_bytes(name, b)).collect()
}

/// An environment variable, its name and its value, as the text Yori's own
/// types hold: either that isn't UTF-8 refuses it, naming it.
pub fn variable_of(name: Vec<u8>, value: Vec<u8>) -> Result<(String, String)> {
    Ok((
        text_of_bytes("an environment variable's name", name)?,
        text_of_bytes("an environment variable's value", value)?,
    ))
}

/// `texts`, a program's arguments, as the wire has them: each one's UTF-8
/// bytes.
pub fn bytes_of_texts(texts: &[String]) -> Vec<Vec<u8>> {
    texts.iter().map(|text| text.as_bytes().to_vec()).collect()
}

/// A check's refusal in words, as the holder protocol's refusals are.
pub(crate) fn said<T>(checked: Result<T>) -> std::result::Result<T, String> {
    checked.map_err(|why| format!("{why:#}"))
}
