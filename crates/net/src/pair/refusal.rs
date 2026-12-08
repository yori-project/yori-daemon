//! What one side of a `yori-pair` connection tells the other as it
//! refuses (`Refused`), and what it keeps for itself. The side told shows
//! the words as they are ("…: nothing was paired"), so they are written
//! for it: "this machine" is the one reading, "that machine" the one that
//! refused. The refuser's own words, for its log and its person, are
//! written for it.

use super::{Msg, Wire};

impl Wire {
    /// Refuse `sent`, which came where `due` was due: the other end is
    /// told it sent it. This side's words for it.
    pub async fn refuse_unexpected(&mut self, sent: &Msg, due: &str) -> anyhow::Error {
        self.refuse(&format!("this machine sent {} where {due} was due", sent.kind())).await;
        anyhow::anyhow!("the other end sent {} where {due} was due", sent.kind())
    }
}
