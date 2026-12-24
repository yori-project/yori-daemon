use super::*;

#[test]
fn exact_ids_and_absolute_paths_only() {
    for (session, terminal, folder) in [(0, 1, "/work"), (1, 0, "/work"), (1, 1, "work"), (1, 1, "/bad\0")] {
        assert_eq!(SourceAddress::new(session, terminal, folder.into()), Err(Refusal::InvalidRequest));
    }
    assert!(SourceAddress::new(1, 2, "/work".into()).is_ok());
    assert!(SourceAddress::new(1, 2, format!("/{}", "x".repeat(4096))).is_err());
}

#[test]
fn command_preserves_literal_arguments_and_enforces_bounds() {
    let args = vec!["$(not-executed)".into(), ";literal".into(), "two words".into(), String::new()];
    let command = Command::new("/opt/agent".into(), args.clone()).unwrap();
    assert_eq!(command.arguments(), args);
    assert_eq!(command.argv()[1..], args);
    assert!(Command::new("agent".into(), vec![]).is_err());
    assert!(Command::new("/agent".into(), vec!["bad\0".into()]).is_err());
    assert!(Command::new("/agent".into(), vec![String::new(); 65]).is_err());
    assert!(Command::new("/agent".into(), vec!["x".repeat(4097)]).is_err());
    assert!(Command::new("/agent".into(), vec!["x".repeat(4096); 4]).is_err());
}

#[test]
fn brief_is_exact_and_debug_is_redacted() {
    let text = "private reviewed context\n\t日本語";
    let brief = ReviewedBrief::new(text.into()).unwrap();
    assert_eq!(brief.as_str(), text);
    assert_eq!(format!("{brief:?}"), "ReviewedBrief([redacted])");
    for text in ["", "\r", "\0", "\u{7f}", "\u{85}", "\x1b[201~"] {
        assert_eq!(ReviewedBrief::new(text.into()), Err(Refusal::InvalidRequest));
    }
    assert!(ReviewedBrief::new("x".repeat(64 << 10)).is_ok());
    assert!(ReviewedBrief::new("x".repeat((64 << 10) + 1)).is_err());
}

#[test]
fn binding_has_one_canonical_length_and_redacted_debug() {
    for length in [0, 1, 31, 33, 1024] {
        assert_eq!(Fingerprint::read(&vec![9; length]), Err(InvalidFingerprint));
    }
    let binding = Fingerprint::read(&[9; 32]).unwrap();
    assert_eq!(binding.bytes(), &[9; 32]);
    assert_eq!(format!("{binding:?}"), "Fingerprint([redacted])");
}
