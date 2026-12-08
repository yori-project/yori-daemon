//! Linux's `/proc`: which processes there are, and what a process's
//! `stat` line says of it. Read here only, so the line's quirks (a
//! command name that may hold spaces and parentheses) are dealt with once.

/// What `/proc/<pid>/stat` says of a process, the fields Yori reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    /// Its state: `R`, `S`, `Z` (exited, not yet waited for), `X` (dead)…
    pub state: char,
    /// Its parent's pid.
    pub parent: u32,
    /// The foreground process group of its controlling terminal, if it
    /// has one.
    pub foreground_group: Option<u32>,
    /// When it started, in clock ticks since boot.
    pub started: u64,
}

/// Where each field is among those after the command name (`stat`'s
/// fields 3, 4, 8 and 22, counted from 1, in proc(5)).
const STATE: usize = 0;
const PARENT: usize = 1;
const FOREGROUND_GROUP: usize = 5;
const STARTED: usize = 19;

impl Stat {
    /// `/proc/<pid>/stat`, if the process is there to read.
    pub fn of(pid: u32) -> Option<Stat> {
        Stat::parse(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
    }

    /// A `stat` line, `pid (command) state ppid …`: its fields counted
    /// from the command's last `)`, as the command may hold spaces and
    /// parentheses itself.
    pub fn parse(line: &str) -> Option<Stat> {
        let fields: Vec<&str> = line.rsplit_once(')')?.1.split_whitespace().collect();
        let group: i64 = fields.get(FOREGROUND_GROUP)?.parse().ok()?;
        Some(Stat {
            state: fields.get(STATE)?.chars().next()?,
            parent: fields.get(PARENT)?.parse().ok()?,
            // -1 (or 0) when it has no controlling terminal.
            foreground_group: u32::try_from(group).ok().filter(|g| *g > 0),
            started: fields.get(STARTED)?.parse().ok()?,
        })
    }

    /// Exited (a zombie) or dead: no longer running anything.
    pub fn has_exited(&self) -> bool {
        matches!(self.state, 'Z' | 'X')
    }
}

/// Every process's pid, each directory of `/proc` named by a number. A
/// caller that must stay bounded takes as many as it can hold.
pub fn pids() -> std::io::Result<impl Iterator<Item = u32>> {
    Ok(std::fs::read_dir("/proc")?.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real line's shape: 52 fields, the command in parentheses.
    fn line(command: &str, state: char, parent: u32, foreground: i64, started: u64) -> String {
        let mut fields = vec!["0".to_string(); 52];
        fields[0] = "812".into();
        fields[1] = format!("({command})");
        fields[2] = state.to_string();
        fields[3] = parent.to_string();
        fields[7] = foreground.to_string();
        fields[21] = started.to_string();
        fields.join(" ")
    }

    #[test]
    fn the_fields_are_read_past_a_command_holding_spaces_and_parentheses() {
        let read = Stat::parse(&line("a (b) c", 'Z', 4321, 77, 123_456)).unwrap();
        assert_eq!(read, Stat { state: 'Z', parent: 4321, foreground_group: Some(77), started: 123_456 });
        assert!(read.has_exited());
        let running = Stat::parse(&line("yori", 'S', 1, -1, 9)).unwrap();
        assert_eq!((running.foreground_group, running.has_exited()), (None, false));
        assert_eq!(Stat::parse("812 (yori"), None);
        assert_eq!(Stat::parse("812 (yori) S 1"), None, "a line cut short");
    }

    #[test]
    fn this_process_is_listed_and_its_parent_read() {
        let me = std::process::id();
        assert!(pids().unwrap().any(|pid| pid == me));
        let stat = Stat::of(me).unwrap();
        // SAFETY: getppid has no preconditions.
        assert_eq!(i64::from(stat.parent), i64::from(unsafe { libc::getppid() }));
        assert!(!stat.has_exited(), "{stat:?}");
    }
}
