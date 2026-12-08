//! What the person's terminal sends while attached: their keys, and its
//! answers to what its look is, taken out of them while they may come.

use super::look::{Own, Replies};
use super::{QUERY_CAP, QUERY_EXIT_WAIT, QUERY_GIVE_UP, QUERY_WAIT};
use std::pin::Pin;
use tokio::sync::mpsc;

/// What the person's terminal sends: their keys, with its answers to what
/// its look is taken out of them while those may still come.
pub(super) struct Input {
    pub(super) keys: mpsc::Receiver<Vec<u8>>,
    /// The answers looked for; `None` once all are in, or given up on.
    pub(super) replies: Option<Replies>,
    /// When the person's terminal was asked.
    asked: tokio::time::Instant,
    /// When answers stop being looked for, unless some came.
    pub(super) give_up: Pin<Box<tokio::time::Sleep>>,
}

impl Input {
    /// The person's terminal was just asked what its look is.
    pub(super) fn asked(keys: mpsc::Receiver<Vec<u8>>) -> Input {
        let replies = Some(Replies::default());
        let asked = tokio::time::Instant::now();
        let give_up = Box::pin(tokio::time::sleep(QUERY_GIVE_UP));
        Input { keys, replies, asked, give_up }
    }

    /// A short wait for the answers, never more: a terminal that doesn't
    /// answer still attaches at once. (The terminal's events wait in the
    /// attachment meanwhile.) The keys typed meanwhile.
    pub(super) async fn first_answers(&mut self, own: &mut Own) -> Vec<u8> {
        let mut early = Vec::new();
        let wait = tokio::time::sleep(QUERY_WAIT);
        tokio::pin!(wait);
        while let Some(r) = self.replies.as_mut().filter(|r| !r.done()) {
            tokio::select! {
                _ = &mut wait => break,
                Some(bytes) = self.keys.recv() => early.extend(r.filter(&bytes, own)),
            }
        }
        if self.replies.as_ref().is_some_and(Replies::done) {
            self.replies = None;
        }
        early
    }

    /// `bytes` from the person's terminal, with any answers taken out:
    /// their keys.
    pub(super) fn filter(&mut self, bytes: Vec<u8>, own: &mut Own) -> Vec<u8> {
        match self.replies.as_mut() {
            Some(r) => {
                let keys = r.filter(&bytes, own);
                if r.done() {
                    self.replies = None;
                }
                keys
            }
            None => bytes,
        }
    }

    /// The time to give up on answers came. A terminal that has answered
    /// is waited for, up to [`QUERY_CAP`] after asking; otherwise what was
    /// held as a possible answer is keys again, given back.
    pub(super) fn waited(&mut self) -> Vec<u8> {
        let cap = self.asked + QUERY_CAP;
        if self.replies.as_ref().is_some_and(Replies::answered) && self.give_up.deadline() < cap {
            // It answers: wait for the rest, however late.
            self.give_up.as_mut().reset(cap);
            return Vec::new();
        }
        self.replies.take().map(Replies::finish).unwrap_or_default()
    }

    /// Answers still on their way would be echoed once raw mode is off:
    /// take them in first, a while if some came, briefly if none did (the
    /// terminal may never answer).
    pub(super) async fn finish(&mut self, own: &mut Own) {
        let Some(mut r) = self.replies.take() else { return };
        let wait = if r.answered() { QUERY_EXIT_WAIT } else { QUERY_WAIT };
        let until = self.give_up.deadline().min(tokio::time::Instant::now() + wait);
        let rest = async {
            while let Some(bytes) = self.keys.recv().await {
                r.filter(&bytes, own);
                if r.done() {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout_at(until, rest).await;
    }
}
