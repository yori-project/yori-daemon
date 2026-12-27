//! A broken or overlapping marker pair is never an invitation to delete text.

use super::Action;
use std::io;

const BEGIN: &str = "<!-- yori-tools:begin -->";
const END: &str = "<!-- yori-tools:end -->";
const OLD_BEGIN: &str = "<!-- yori-helpers:begin -->";
const OLD_END: &str = "<!-- yori-helpers:end -->";
const GUIDE: &str = "Inside a Yori terminal, ask listening apps to show a file with `yori open path:line`
or show Changes with `yori diff [path]`. Delivery does not confirm display.
Start a helper with `yori run -- command args`. Use its address with
`yori read <terminal>` for its screen and `yori wait <terminal>` for its turn.";

pub(super) fn merge(text: &str, action: Action) -> io::Result<String> {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let block = format!("{BEGIN}\n{GUIDE}\n{END}").replace('\n', newline);
    let mut result = String::new();
    let mut closing = None;
    let mut installed = false;
    for line in text.split_inclusive('\n') {
        let mark = line.trim();
        match (closing, mark) {
            (None, BEGIN | OLD_BEGIN) => {
                closing = Some(if mark == BEGIN { END } else { OLD_END });
                if action == Action::Install && !installed {
                    result.push_str(&block);
                    installed = true;
                }
            }
            (Some(end), s) if s == end => {
                closing = None;
                if result.ends_with(END) && line.ends_with('\n') {
                    result.push_str(newline);
                }
            }
            (_, BEGIN | END | OLD_BEGIN | OLD_END) => return Err(io::Error::other("conflicting instruction markers")),
            (None, _) => result.push_str(line),
            _ => {}
        }
    }
    if closing.is_some() {
        return Err(io::Error::other("unclosed instruction block"));
    }
    if !installed && action == Action::Install {
        // Keep an unterminated last line exactly reversible on removal.
        if !result.is_empty() && !result.ends_with('\n') {
            return Ok(format!("{block}{newline}{result}"));
        }
        result.push_str(&block);
        result.push_str(newline);
    }
    Ok(result)
}
