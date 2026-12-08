//! Names of machines and members: labels only, since
//! everything is decided by key. A machine names itself after its host name
//! (or `name` in `config.toml`) and offers it when pairing or joining; the
//! other side keeps it as its own local name for that key, unique there,
//! changed only there.

/// The longest name, in characters.
pub const MAX_NAME: usize = 64;

/// The most characters of any text another machine sends that is shown or
/// logged here ([`peer_text`]).
pub const MAX_PEER_TEXT: usize = 200;

/// A character that must never reach a screen or a log from text someone
/// else wrote: a control character (C0, DEL, C1: an escape sequence starts
/// with one), a line or paragraph separator (U+2028, U+2029), or a format
/// character (Unicode's Cf: the bidirectional marks, overrides and
/// isolates, which can make a line read as something else; the zero-width
/// ones; the tag characters, which hide words from people while a program
/// reading the text still sees them). One rule for names, what peers say
/// and what people write in a chat.
pub fn is_unsafe_char(c: char) -> bool {
    c.is_control() || c == '\u{2028}' || c == '\u{2029}' || FORMAT.iter().any(|range| range.contains(&c))
}

/// Unicode's format characters (general category Cf, Unicode 16).
const FORMAT: &[std::ops::RangeInclusive<char>] = &[
    '\u{ad}'..='\u{ad}',
    '\u{600}'..='\u{605}',
    '\u{61c}'..='\u{61c}',
    '\u{6dd}'..='\u{6dd}',
    '\u{70f}'..='\u{70f}',
    '\u{890}'..='\u{891}',
    '\u{8e2}'..='\u{8e2}',
    '\u{180e}'..='\u{180e}',
    '\u{200b}'..='\u{200f}',
    '\u{202a}'..='\u{202e}',
    '\u{2060}'..='\u{2064}',
    '\u{2066}'..='\u{206f}',
    '\u{feff}'..='\u{feff}',
    '\u{fff9}'..='\u{fffb}',
    '\u{110bd}'..='\u{110bd}',
    '\u{110cd}'..='\u{110cd}',
    '\u{13430}'..='\u{1343f}',
    '\u{1bca0}'..='\u{1bca3}',
    '\u{1d173}'..='\u{1d17a}',
    '\u{e0001}'..='\u{e0001}',
    '\u{e0020}'..='\u{e007f}',
];

/// Text another machine sent (a refusal's reason, a close reason, what it
/// calls itself), made safe to show and to log: every unsafe character
/// ([`is_unsafe_char`]: a newline, an escape, a bidi override) becomes a
/// space, and it is cut at [`MAX_PEER_TEXT`] characters (`…` saying so).
/// Every piece of peer text goes through this before it is shown or logged
/// (a peer's bytes are untrusted).
pub fn peer_text(text: &str) -> String {
    let mut out = String::new();
    for (n, c) in text.chars().enumerate() {
        if n == MAX_PEER_TEXT {
            out.push('…');
            break;
        }
        out.push(if is_unsafe_char(c) { ' ' } else { c });
    }
    out
}

/// Text another program printed (a server's, a fetch's), made safe to show:
/// each unsafe character ([`is_unsafe_char`]: an escape, a carriage return,
/// a bidi override) becomes a space, and lines stay lines.
pub fn shown_lines(text: &str) -> String {
    text.chars().map(|c| if c != '\n' && is_unsafe_char(c) { ' ' } else { c }).collect()
}

/// What a machine whose host name gives no name is called.
const FALLBACK: &str = "machine";

/// `name` fit to be a name, as session names are: no `/`, `:` or control
/// characters, trimmed, at most [`MAX_NAME`] characters, not blank (`None`
/// if nothing is left). A name made only of hex digits and spaces is fine:
/// a fingerprint prefix is looked up after names.
pub fn clean_name(name: &str) -> Option<String> {
    let clean: String = name
        .chars()
        .filter(|c| !is_unsafe_char(*c))
        .map(|c| if c == '/' || c == ':' { '-' } else { c })
        .take(MAX_NAME)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

/// What a machine with host name `host` calls itself.
pub fn machine_name(host: &str) -> String {
    usable_name(host).unwrap_or_else(|| FALLBACK.into())
}

/// `name` reads as a fingerprint (8 or more hex digits, spaces or not) or
/// as a key: it could stand for another key where people name someone, so
/// it is never a name (a member called `4f2c91d0` would shadow the device
/// whose fingerprint starts so).
pub fn looks_like_a_key(name: &str) -> bool {
    let digits: String = name.chars().filter(|c| !c.is_whitespace()).collect();
    let hex = digits.len() >= 8 && digits.chars().all(|c| c.is_ascii_hexdigit());
    hex || crate::key::PublicKey::parse(name).is_ok()
}

/// `name` as [`clean_name`] makes it, if it is then a name and doesn't
/// read as a fingerprint or a key ([`looks_like_a_key`]).
pub fn usable_name(name: &str) -> Option<String> {
    clean_name(name).filter(|n| !looks_like_a_key(n))
}

/// `wanted`, or the first of `wanted-2`, `wanted-3`, … that `taken` says is
/// free, each at most [`MAX_NAME`] characters.
pub fn unique_name(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(wanted) {
        return wanted.to_string();
    }
    (2u32..)
        .map(|n| {
            let suffix = format!("-{n}");
            let room = MAX_NAME.saturating_sub(suffix.chars().count());
            let base: String = wanted.chars().take(room).collect();
            format!("{}{suffix}", base.trim_end())
        })
        .find(|name| !taken(name))
        .unwrap_or_else(|| wanted.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_shown_keeps_its_lines_and_nothing_that_could_act_on_a_terminal() {
        assert_eq!(super::shown_lines("ok\x1b]0;owned\x07\nnext\r"), "ok ]0;owned \nnext ");
        assert_eq!(super::shown_lines("a\u{202e}b"), "a b");
    }

    use super::*;

    #[test]
    fn peer_text_keeps_nothing_that_could_act_on_a_terminal_or_forge_a_line() {
        let evil = "ok\u{1b}]52;c;aGk=\u{7}\u{1b}[2J\nyori: forged\r\u{9b}31m\u{202e}rev\u{2066}iso\u{2069}\u{202a}";
        let clean = peer_text(evil);
        assert!(!clean.chars().any(is_unsafe_char), "{clean:?}");
        assert!(clean.starts_with("ok "), "{clean:?}");
        assert!(!clean.contains('\n') && !clean.contains('\u{1b}'));
        // Invisible, direction-changing and hiding characters too.
        for hidden in ['\u{200e}', '\u{200f}', '\u{61c}', '\u{2028}', '\u{2029}', '\u{200b}', '\u{200d}']
            .into_iter()
            .chain(['\u{2060}', '\u{feff}', '\u{e0041}', '\u{e007f}', '\u{ad}'])
        {
            assert!(is_unsafe_char(hidden), "{:x}", hidden as u32);
        }
        for plain in ['a', 'é', '\u{1f600}', '\u{4e2d}', ' '] {
            assert!(!is_unsafe_char(plain), "{plain:?}");
        }
        // Cut, saying so.
        let long = peer_text(&"é".repeat(500));
        assert_eq!(long.chars().count(), MAX_PEER_TEXT + 1);
        assert!(long.ends_with('…'));
        assert_eq!(peer_text("plain text, as it was"), "plain text, as it was");
        // A name never holds one either.
        assert_eq!(clean_name("st\u{202e}udio\u{1b}").as_deref(), Some("studio"));
    }

    #[test]
    fn a_host_name_is_made_fit_to_be_a_name() {
        assert_eq!(machine_name("studio"), "studio");
        assert_eq!(machine_name("  dev:box/one\n"), "dev-box-one");
        assert_eq!(machine_name("\u{1b}[31m"), "[31m");
        assert_eq!(machine_name(""), "machine");
        assert_eq!(machine_name(&"x".repeat(100)).chars().count(), MAX_NAME);
        assert_eq!(clean_name(" \t "), None);
        // Bidirectional overrides and isolates go too: they could make it
        // read as another name.
        assert_eq!(clean_name("kai\u{202e}iam"), Some("kaiiam".into()));
        assert_eq!(clean_name("\u{2066}matt\u{2069}\u{202a}\u{7}"), Some("matt".into()));
        assert_eq!(clean_name("ünï"), Some("ünï".into()));
    }

    #[test]
    fn a_name_that_reads_as_a_fingerprint_or_a_key_is_none() {
        for shadow in ["4f2c91d0", "4f2c 91d0 77ab a91e", "4F2C91D077ABA91E", "0123456789abcdef0"] {
            assert!(looks_like_a_key(shadow), "{shadow}");
            assert_eq!(usable_name(shadow), None, "{shadow}");
        }
        let key = crate::key::DeviceKey::generate().unwrap().public().to_string();
        assert_eq!(usable_name(&key), None);
        for fine in ["kai", "4f2c", "cafe-1234", "deadbeef-laptop", "studio-2"] {
            assert_eq!(usable_name(fine).as_deref(), Some(fine), "{fine}");
        }
        assert_eq!(machine_name("deadbeef"), "machine");
    }

    #[test]
    fn a_name_that_clashes_is_suffixed() {
        let taken = ["studio", "studio-2"];
        assert_eq!(unique_name("laptop", |n| taken.contains(&n)), "laptop");
        assert_eq!(unique_name("studio", |n| taken.contains(&n)), "studio-3");
        let long = "y".repeat(MAX_NAME);
        let named = unique_name(&long, |n| n == long);
        assert_eq!(named.chars().count(), MAX_NAME);
        assert!(named.ends_with("-2"), "{named}");
    }
}
