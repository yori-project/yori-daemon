//! Where what this process's dials of other machines say goes: a socket that
//! can't be had on a network, the networks that can't be heard changing. Each
//! line goes to stderr, the command line's log; but while `yori attach` holds
//! the person's terminal in raw mode, where a line would land in the middle of
//! the window, the window shows the latest on its status line (when no other
//! note is up) and every line is kept, the latest [`HELD`] of them, and written
//! to stderr once the window lets go of the terminal.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// The most lines kept while a window holds the terminal.
const HELD: usize = 64;

/// Writes one line to the command line's log.
pub(crate) type Write = Arc<dyn Fn(&str) + Send + Sync>;

/// Where this process's dials say what they must. Clones share it.
#[derive(Clone)]
pub(crate) struct Saying {
    write: Write,
    window: Arc<Mutex<Option<Held>>>,
}

/// What is said while a window holds the terminal.
struct Held {
    latest: watch::Sender<Option<String>>,
    lines: VecDeque<String>,
    /// Lines said past the most kept.
    dropped: usize,
}

impl Saying {
    /// What is said goes through `write`, but while a window holds the
    /// terminal.
    pub(crate) fn new(write: Write) -> Saying {
        Saying { write, window: Arc::default() }
    }

    /// What the dials say through.
    pub(crate) fn log(&self) -> Arc<dyn Fn(String) + Send + Sync> {
        let saying = self.clone();
        Arc::new(move |line| saying.say(line))
    }

    fn say(&self, line: String) {
        let mut window = self.window.lock().unwrap();
        let Some(held) = window.as_mut() else { return (self.write)(&line) };
        if held.lines.len() >= HELD {
            held.lines.pop_front();
            held.dropped += 1;
        }
        held.lines.push_back(line.clone());
        held.latest.send_replace(Some(line));
    }

    /// What is said goes to the window that holds what this returns, the
    /// latest line kept for it, until it is dropped.
    pub(crate) fn to_window(&self) -> ToWindow {
        let (latest, said) = watch::channel(None);
        *self.window.lock().unwrap() = Some(Held { latest, lines: VecDeque::new(), dropped: 0 });
        ToWindow { saying: self.clone(), lines: said }
    }
}

/// What a window hears of what is said while it holds the terminal.
pub(crate) struct ToWindow {
    saying: Saying,
    pub lines: watch::Receiver<Option<String>>,
}

impl Drop for ToWindow {
    /// What was said meanwhile is written to the log, in order.
    fn drop(&mut self) {
        let Some(held) = self.saying.window.lock().unwrap().take() else { return };
        if held.dropped > 0 {
            (self.saying.write)(&format!("yori: {} earlier lines weren't kept while attached", held.dropped));
        }
        held.lines.iter().for_each(|line| (self.saying.write)(line));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A log that keeps what is written to it.
    fn kept() -> (Write, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let keeping = lines.clone();
        (Arc::new(move |line: &str| keeping.lock().unwrap().push(line.to_string())), lines)
    }

    #[test]
    fn what_is_said_while_a_window_holds_the_terminal_goes_to_it_and_the_log_once_it_lets_go() {
        let (write, written) = kept();
        let saying = Saying::new(write);
        let log = saying.log();
        log("yori: before".into());
        let window = saying.to_window();
        let mut said = window.lines.clone();
        log("yori: no socket to reach the relay from on this network".into());
        log("yori: a socket to reach the relay from again".into());
        assert_eq!(said.borrow_and_update().as_deref(), Some("yori: a socket to reach the relay from again"));
        assert_eq!(*written.lock().unwrap(), ["yori: before"], "written into the window");
        drop(window);
        let lines = written.lock().unwrap().clone();
        assert_eq!(
            lines[1..],
            ["yori: no socket to reach the relay from on this network", "yori: a socket to reach the relay from again"]
        );
        log("yori: after".into());
        assert!(said.has_changed().is_err(), "said to a window that let go of the terminal");
        assert_eq!(written.lock().unwrap().last().map(String::as_str), Some("yori: after"));
    }

    #[test]
    fn a_window_keeps_only_so_many_lines_and_says_how_many_more_there_were() {
        let (write, written) = kept();
        let saying = Saying::new(write);
        let log = saying.log();
        let window = saying.to_window();
        (0..HELD + 3).for_each(|n| log(format!("line {n}")));
        drop(window);
        let lines = written.lock().unwrap().clone();
        assert_eq!(lines.len(), HELD + 1);
        assert!(lines[0].contains("3 earlier lines"), "{:?}", lines[0]);
        assert_eq!(lines[1], "line 3");
    }
}
