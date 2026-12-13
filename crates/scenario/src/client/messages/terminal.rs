//! A terminal's channel: attaching to it, its screen fed, and what happened
//! to it.

use super::super::replies::Reply;
use super::super::term_view::TermView;
use super::super::view::View;
use std::time::Duration;
use yori_proto::ServerMsg;

impl View {
    /// A terminal attached on `channel`, or the screen of the one at
    /// `address` fed or redrawn, or who is here told.
    pub(super) fn screen_told(&mut self, channel: u16, address: Option<&str>, msg: ServerMsg, at: Duration) {
        if let ServerMsg::Attached { .. } = msg {
            return self.attached(channel, msg);
        }
        let Some(t) = address.and_then(|a| self.terminal_mut(a)) else { return };
        match msg {
            ServerMsg::Output(bytes) => t.output(&bytes, at),
            ServerMsg::History { bytes, last } => t.history(&bytes, last),
            ServerMsg::Screen(bytes) => {
                t.redrawn(&bytes);
                t.redraws += 1;
            }
            ServerMsg::Presence(p) => t.present(p, at),
            _ => unreachable!("only a terminal's screen is told here"),
        }
    }

    /// What happened to the terminal at `address`: an ask, its end, its
    /// agent's status, or its being taken private (its `Closed` follows).
    pub(super) fn terminal_state_told(&mut self, address: Option<&str>, msg: ServerMsg) {
        let Some(t) = address.and_then(|a| self.terminal_mut(a)) else { return };
        match msg {
            ServerMsg::ControlRequested { by } => t.asked_by.push(by),
            // How an ask ended, each side's.
            ServerMsg::AskEnded { outcome } => t.ask_ended.push(outcome),
            ServerMsg::AskWithdrawn { by, outcome } => t.withdrawn.push((by, outcome)),
            ServerMsg::Exited { code } => t.ended = Some(code),
            ServerMsg::Lost => {
                t.lost = true;
                t.ended = Some(None);
            }
            ServerMsg::ScreenApproximate => t.approximate = true,
            ServerMsg::AgentStatus(status) => t.agent.push(status),
            ServerMsg::TakenPrivate { by } => t.taken_private = Some(by),
            _ => unreachable!("only what happened to a terminal is told here"),
        }
    }

    /// A terminal attached on `channel`: a fresh screen, keeping what was
    /// seen before if it was attached already.
    fn attached(&mut self, channel: u16, msg: ServerMsg) {
        let ServerMsg::Attached { id, terminal, cols, rows, screen, .. } = msg else {
            unreachable!("only Attached attaches a terminal")
        };
        let fresh = match TermView::new(cols, rows) {
            Ok(t) => t,
            Err(e) => {
                self.closed = Some(format!("the daemon attached a {cols}x{rows} screen: {e:#}"));
                return;
            }
        };
        let with_history = self.with_history.remove(&id);
        let t = match self.terminals.iter().position(|(n, _)| *n == terminal) {
            Some(i) => {
                let t = &mut self.terminals[i].1;
                t.attached_again(fresh);
                t
            }
            None => {
                self.terminals.push((terminal.clone(), fresh));
                let last = self.terminals.len() - 1;
                &mut self.terminals[last].1
            }
        };
        t.shown_on_attach((cols, rows), screen, with_history);
        self.channels.insert(channel, terminal.clone());
        self.reply(Some(id), Reply::Attached(terminal));
    }
}
