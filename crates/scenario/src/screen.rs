//! A protocol person's screen: the terminal core (`crates/vt`, our
//! libghostty-vt wrapper) fed with what the daemon sent them, so
//! expectations check exactly what that person would see.

pub use yori_vt::Screen;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_what_was_fed() {
        let mut t = Screen::new(20, 3).unwrap();
        t.feed(b"hello\r\n\x1b[1mworld\x1b[0m\x1b]2;a title\x07");
        assert_eq!(t.rows(), ["hello", "world", ""]);
        assert!(t.text().contains("world"), "{:?}", t.text());
        assert_eq!(t.title().as_deref(), Some("a title"));
        assert!(t.styled().windows(4).any(|w| w == b"\x1b[1m"), "{:?}", t.styled());
    }

    #[test]
    fn resizes_and_refuses_an_empty_size() {
        let mut t = Screen::new(80, 24).unwrap();
        t.resize(100, 30).unwrap();
        assert_eq!(t.size(), (100, 30));
        assert!(t.resize(0, 30).is_err());
        assert!(Screen::new(80, 0).is_err());
    }
}
