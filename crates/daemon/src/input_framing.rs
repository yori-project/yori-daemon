pub(crate) const PASTE_START: &[u8] = b"\x1b[200~";
pub(crate) const PASTE_END: &[u8] = b"\x1b[201~";

#[derive(Debug, Default, Clone)]
pub(crate) struct PasteScan {
    pub(crate) open: bool,
    pub(crate) tail: Vec<u8>,
}

impl PasteScan {
    pub(crate) fn idle(&self) -> bool {
        let prefix = (1..PASTE_START.len())
            .any(|length| self.tail.ends_with(&PASTE_START[..length]) || self.tail.ends_with(&PASTE_END[..length]));
        !self.open && !prefix
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        let keep = PASTE_END.len() - 1;
        let across = || {
            let mut joined = self.tail.clone();
            joined.extend_from_slice(&bytes[..bytes.len().min(keep)]);
            last_marker(&joined)
        };
        if let Some(open) = last_marker(bytes).or_else(across) {
            self.open = open;
        }
        if bytes.len() >= keep {
            self.tail = bytes[bytes.len() - keep..].to_vec();
        } else {
            self.tail.extend_from_slice(bytes);
            let cut = self.tail.len().saturating_sub(keep);
            self.tail.drain(..cut);
        }
    }
}

fn last_marker(bytes: &[u8]) -> Option<bool> {
    let mut end = bytes.len();
    while let Some(at) = bytes[..end].iter().rposition(|&byte| byte == 0x1b) {
        let rest = &bytes[at..];
        if rest.starts_with(PASTE_START) {
            return Some(true);
        }
        if rest.starts_with(PASTE_END) {
            return Some(false);
        }
        end = at;
    }
    None
}

#[cfg(test)]
mod tests;
