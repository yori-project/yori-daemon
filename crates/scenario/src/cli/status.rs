//! The CLI's window title read back as who drives, who is here and what it
//! notes: the status line a person reads.

/// Who drives, as the CLI's title says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Driver {
    Me,
    Nobody,
    Named(String),
}

/// The CLI's window title read back: `yori pair · make · kai drives ·
/// with kai, bob · screen is 120×40, cropped · alice asks to drive: ^] y ·
/// ^] ? keys`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub terminal: String,
    /// The other machine it is on (`yori pair on studio · ...`), if it isn't
    /// this one.
    pub on: Option<String>,
    /// The program's own title, when it set one.
    pub program_title: Option<String>,
    /// `None` until the CLI has heard who is here.
    pub driver: Option<Driver>,
    /// Everyone else who is here, in the CLI's order.
    pub with: Vec<String>,
    /// `120×40` or `120×40, cropped`: the terminal's size, when their
    /// window isn't it.
    pub screen: Option<String>,
    /// Who asks this driver for control.
    pub asked_by: Option<String>,
    /// Whom this window asks for control (`asked kai: ^] t cancels`).
    pub asked: Option<String>,
    /// The last part: a note, an error, or the keys hint.
    pub note: Option<String>,
}

impl Status {
    /// It is the status of `terminal`: by its name alone, or as its window
    /// is called on another machine (`pair on studio`).
    pub fn names(&self, terminal: &str) -> bool {
        self.terminal == terminal || self.on.as_ref().is_some_and(|m| format!("{} on {m}", self.terminal) == terminal)
    }

    pub fn parse(title: &str) -> Option<Status> {
        let parts: Vec<&str> = title.split(" · ").collect();
        let first = parts.first()?.strip_prefix("yori ")?;
        // `pair on studio`: a machine's name is lower case letters, digits
        // and dashes, so the last ` on ` before one is where it starts.
        let (terminal, on) = match first.rsplit_once(" on ") {
            Some((t, m))
                if !m.is_empty() && m.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') =>
            {
                (t.to_string(), Some(m.to_string()))
            }
            _ => (first.to_string(), None),
        };
        let mut s = Status {
            terminal,
            on,
            program_title: None,
            driver: None,
            with: Vec::new(),
            screen: None,
            asked_by: None,
            asked: None,
            note: None,
        };
        let rest = &parts[1..];
        let driver = |part: &str| match part {
            "you drive" => Some(Driver::Me),
            "nobody drives" => Some(Driver::Nobody),
            _ => part.strip_suffix(" drives").map(|name| Driver::Named(name.into())),
        };
        // The program's title comes before who drives (or, before the CLI
        // knows who is here, before the note), and may itself hold " · ".
        let (title_parts, after) = match rest.iter().rposition(|p| driver(p).is_some()) {
            Some(d) => {
                s.driver = driver(rest[d]);
                (&rest[..d], &rest[d + 1..])
            }
            None => rest.split_at(rest.len().saturating_sub(1)),
        };
        s.program_title = Some(title_parts.join(" · ")).filter(|t| !t.is_empty());
        for part in after {
            if let Some(names) = part.strip_prefix("with ") {
                s.with = names.split(", ").map(str::to_string).collect();
            } else if let Some(size) = part.strip_prefix("screen is ") {
                s.screen = Some(size.into());
            } else if let Some(name) = part.strip_suffix(" asks to drive: ^] y") {
                s.asked_by = Some(name.into());
            } else if let Some(name) = part.strip_prefix("asked ").and_then(|p| p.strip_suffix(": ^] t cancels")) {
                s.asked = Some(name.into());
            } else if *part == "type to drive" {
                // After "nobody drives": the first key takes it (D26).
            } else {
                s.note = Some(part.to_string());
            }
        }
        Some(s)
    }
}

#[cfg(test)]
mod tests;
