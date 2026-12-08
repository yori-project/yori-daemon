//! A program's report of its working directory (OSC 7), as the path it names.

/// What a program reported as its directory: `file://host/path` (OSC 7,
/// percent-encoded) becomes `/path`; anything else is kept as sent.
pub(super) fn cwd_from_report(report: &[u8]) -> String {
    let report = trim_nuls(report);
    let path = match report.strip_prefix(b"file://") {
        Some(rest) => match rest.iter().position(|&b| b == b'/') {
            Some(slash) => percent_decode(&rest[slash..]),
            None => return String::new(),
        },
        None => report.to_vec(),
    };
    String::from_utf8_lossy(&path).into_owned()
}

/// libghostty-vt's working-directory string can end in a NUL; it's never
/// part of the path.
pub(super) fn trim_nuls(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    &bytes[..end]
}

fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) =
                (bytes.get(i + 1).and_then(|&b| hex(b)), bytes.get(i + 2).and_then(|&b| hex(b)))
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}
