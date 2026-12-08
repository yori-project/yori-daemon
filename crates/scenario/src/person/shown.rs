//! The text a terminal's bytes showed, with escape sequences taken out, and a
//! clipboard read a program asked for in them.

/// What the bytes showed, as text: escape sequences removed, so a marker
/// split by colour codes is still found.
pub(super) fn shown(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != 0x1b {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        i += 1;
        match bytes.get(i) {
            // CSI: parameters, then one final byte 0x40..=0x7e.
            Some(b'[') => {
                i += 1;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                i += 1;
            }
            // OSC: up to BEL or ESC \.
            Some(b']') => {
                i += 1;
                while i < bytes.len() && bytes[i] != 0x07 && !(bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'\\')) {
                    i += 1;
                }
                i += if bytes.get(i) == Some(&0x07) { 1 } else { 2 };
            }
            Some(_) => i += 1,
            None => {}
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `bytes` would make a terminal ask for the clipboard, and how
/// often: fed to a libghostty-vt terminal that counts its clipboard reads
/// (the rules the daemon's filter follows), as they are, ended by BEL and
/// ended by ST, so one that could still be ended counts too.
pub(super) fn clipboard_read(bytes: &[u8]) -> Option<String> {
    let reads = [b"".as_slice(), b"\x07", b"\x1b\\"]
        .iter()
        .filter_map(|end| {
            let mut screen = yori_vt::Screen::counting_clipboard_reads(80, 24).ok()?;
            screen.feed(bytes);
            screen.feed(end);
            Some(screen.clipboard_reads())
        })
        .max()
        .unwrap_or(0);
    (reads > 0).then(|| format!("{reads} clipboard read(s), as a terminal reads them"))
}

#[cfg(test)]
mod tests;
