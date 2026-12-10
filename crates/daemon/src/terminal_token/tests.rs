use super::*;
use std::os::unix::fs::PermissionsExt as _;

fn home(what: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("yori-token-key-{what}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A token keeps the form every carrier of one looks for, and its key
/// knows it; another key, a made-up token and one changed by a digit
/// don't pass.
#[test]
fn a_token_is_known_by_the_key_that_made_it_and_no_other() {
    let (key, other) = (TokenKey::of_home(None).0, TokenKey::of_home(None).0);
    let token = key.new_token().unwrap();
    assert!(sweep::is_token(&token), "{token}");
    assert!(key.made(&token));
    assert!(!other.made(&token), "another key's");
    assert!(!key.made("0123456789abcdef0123456789abcdef"), "made up");
    let last = if token.ends_with('0') { "1" } else { "0" };
    assert!(!key.made(&format!("{}{last}", &token[..31])), "changed");
    assert!(!key.made("not a token"));
}

/// A home's key is made once, private, and read back by the next daemon,
/// which knows the tokens the first made.
#[test]
fn a_homes_key_is_kept_private_and_read_back() {
    let home = home("kept");
    let (made, said) = TokenKey::of_home(Some(&home));
    assert_eq!(said, None);
    let file = home.join(KEY_FILE);
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    let token = made.new_token().unwrap();
    let (again, _) = TokenKey::of_home(Some(&home));
    assert!(again.made(&token), "the next daemon doesn't know it");
    assert_eq!(again.fingerprint(), made.fingerprint());
    let secret = std::fs::read(&file).unwrap();
    assert_ne!(made.fingerprint().as_slice(), secret.as_slice(), "the fingerprint is the key");
    assert_ne!(TokenKey::of_home(None).0.fingerprint(), made.fingerprint(), "another key's is the same");
    let _ = std::fs::remove_dir_all(&home);
}

/// A key file that can't be used is left as it is and said, never with
/// what it holds; the daemon signs with a key of its own meanwhile.
#[test]
fn a_key_that_cant_be_used_is_left_as_it_is_and_said() {
    let home = home("bad");
    let file = home.join(KEY_FILE);
    std::fs::write(&file, b"too short").unwrap();
    let (key, said) = TokenKey::of_home(Some(&home));
    let said = said.expect("said");
    assert!(said.contains("not 32") && !said.contains("too short"), "{said}");
    assert_eq!(std::fs::read(&file).unwrap(), b"too short");
    assert!(key.made(&key.new_token().unwrap()));
    let _ = std::fs::remove_dir_all(&home);
}
