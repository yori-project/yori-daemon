//! Values that must never reach a log, an error or a panic.

use serde::{Deserialize, Serialize};

/// A secret: its `Debug` and `Display` print `[secret]`, whatever it holds.
/// Only [`Secret::expose`] gives it out, for the one place that uses it.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    pub fn new(value: T) -> Secret<T> {
        Secret(value)
    }

    /// What it holds. Never format it.
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> std::fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}

impl<T> std::fmt::Display for Secret<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_never_prints_what_it_holds() {
        let s = Secret::new("hunter2".to_string());
        assert_eq!(format!("{s:?} {s} {s:#?}"), "[secret] [secret] [secret]");
        assert_eq!(s.expose(), "hunter2");
        // In a struct's derived Debug too.
        #[derive(Debug)]
        #[allow(dead_code)] // Read only by Debug.
        struct Holder {
            code: Secret<String>,
        }
        assert!(!format!("{:?}", Holder { code: s }).contains("hunter2"));
    }
}
