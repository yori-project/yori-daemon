//! Where a daemon, and the holders it runs in its own process, write what
//! they log: stderr unless told otherwise ([`Config::log`](crate::Config)).
//! A `yori daemon` keeps stderr (its log file); the scenario harness
//! gives an in-process machine's daemon a log of its own.

use std::fmt;
use std::sync::Arc;

/// A log sink: called once per message, without a trailing newline (a
/// message may still hold newlines of its own). Cheap to clone.
#[derive(Clone)]
pub struct Log(Arc<dyn Fn(&str) + Send + Sync>);

impl Log {
    /// Each message on its own line on stderr.
    pub fn stderr() -> Log {
        Log(Arc::new(|message| eprintln!("{message}")))
    }

    /// Each message handed to `sink`.
    pub fn to(sink: impl Fn(&str) + Send + Sync + 'static) -> Log {
        Log(Arc::new(sink))
    }

    /// Log one message.
    pub fn write(&self, message: fmt::Arguments<'_>) {
        match message.as_str() {
            Some(text) => (self.0)(text),
            None => (self.0)(&message.to_string()),
        }
    }
}

impl Default for Log {
    fn default() -> Log {
        Log::stderr()
    }
}

impl fmt::Debug for Log {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Log")
    }
}

/// `log!(sink, "format", args…)`: one message to the [`Log`] `sink`.
macro_rules! log {
    ($sink:expr, $($arg:tt)*) => {
        $sink.write(format_args!($($arg)*))
    };
}
pub(crate) use log;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_log_hands_each_message_to_its_sink_whole() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let into = seen.clone();
        let sink = Log::to(move |m| into.lock().unwrap().push(m.to_string()));
        let n = 3;
        log!(sink, "plain");
        log!(sink, "terminal {n} was lost:\nits holder is gone");
        log!(sink.clone(), "{}", "from a clone");
        assert_eq!(*seen.lock().unwrap(), ["plain", "terminal 3 was lost:\nits holder is gone", "from a clone"]);
        assert_eq!(format!("{:?}", Log::default()), "Log");
    }
}
