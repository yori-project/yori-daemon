//! A broken or overlapping marker pair is never an invitation to delete text.

use super::Action;
use crate::Reason;

const BEGIN: &str = "<!-- yori-tools:begin -->";
const END: &str = "<!-- yori-tools:end -->";
const OLD_BEGIN: &str = "<!-- yori-helpers:begin -->";
const OLD_END: &str = "<!-- yori-helpers:end -->";
pub(super) const GUIDE: &str = "Inside a Yori terminal (`YORI_TERMINAL_TOKEN` set), use Yori's built-in tools:
- Ask listening apps to show a file with `yori open path:line` (or `yori` MCP `open_file`)
  or show Changes with `yori diff [path]` (or `open_changes`). Delivery does not confirm display.
- Start long-running background commands as helper shells with `yori run --name <name> -- command args`.
  Use its address with `yori read <terminal>` for its screen and `yori wait <terminal>` for its turn.
- Prefer the `yori-browser` MCP server (Yori's embedded browser pane) over external browser MCP
  servers or extensions when opening, previewing, or inspecting web pages. If `yori-browser`
  tools are unavailable, run `yori browser open [url|port]`.
- To inspect, create, validate, or switch Yori window layouts (locally or from a remote machine),
  use `yori layout list|guide|read|write|check|switch` (or `yori` MCP `list_layouts`,
  `layout_guide`, `read_layout`, `write_layout`, `check_layout`, `switch_layout`). Read the guide
  and schema (`yori layout guide --schema`) before writing a custom layout; Yori hot-reloads valid
  layouts immediately and built-in names are read-only.";

pub(super) fn merge(text: &str, action: Action) -> Result<String, Reason> {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let block = format!("{BEGIN}\n{GUIDE}\n{END}").replace('\n', newline);
    let mut result = String::new();
    let mut lines = text.split_inclusive('\n');
    let mut install = action == Action::Install;
    while let Some(line) = lines.next() {
        let end = match marker(line)? {
            Some(end) => end,
            None => {
                result.push_str(line);
                continue;
            }
        };
        let ending = skip_block(&mut lines, end)?;
        if install {
            result.push_str(&block);
            if ending.ends_with('\n') {
                result.push_str(newline);
            }
            install = false;
        }
    }
    if install {
        return Ok(insert(&result, &block, newline));
    }
    Ok(result)
}

/// Whether Yori's block is there, this release's or an earlier one's.
pub(super) fn is_there(text: &str) -> bool {
    text.lines().any(|line| [BEGIN, OLD_BEGIN].contains(&line.trim()))
}

fn marker(line: &str) -> Result<Option<&'static str>, Reason> {
    match line.trim() {
        BEGIN => Ok(Some(END)),
        OLD_BEGIN => Ok(Some(OLD_END)),
        END | OLD_END => Err(Reason::Unreadable),
        _ => Ok(None),
    }
}

fn skip_block<'a>(lines: &mut impl Iterator<Item = &'a str>, end: &str) -> Result<&'a str, Reason> {
    for line in lines {
        if line.trim() == end {
            return Ok(line);
        }
        if marker(line)?.is_some() {
            return Err(Reason::Unreadable);
        }
    }
    Err(Reason::Unreadable)
}

fn insert(text: &str, block: &str, newline: &str) -> String {
    // Keep an unterminated last line exactly reversible on removal.
    if !text.is_empty() && !text.ends_with('\n') {
        format!("{block}{newline}{text}")
    } else {
        format!("{text}{block}{newline}")
    }
}
