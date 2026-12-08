use super::*;

const TARBALL: &str = "zig-x86_64-linux-0.17.0.tar.xz";

fn pair() -> (minisign::SecretKey, PublicKey) {
    let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let line = pair.pk.to_box().unwrap().into_string();
    (pair.sk, PublicKey::decode(&line).unwrap())
}

/// A signature as ziglang.org makes them: the file named in the trusted comment.
fn signed(secret: &minisign::SecretKey, bytes: &[u8], file: &str) -> String {
    let comment = format!("timestamp:1790965659\tfile:{file}\thashed");
    minisign::sign(None, secret, bytes, Some(&comment), None).unwrap().into_string()
}

#[test]
fn zigs_key_is_a_minisign_key() {
    PublicKey::from_base64(ZIG_PUBLIC_KEY).unwrap();
}

#[test]
fn a_tarball_signed_as_itself_passes() {
    let (secret, key) = pair();
    verify_signed(&key, b"tarball bytes", &signed(&secret, b"tarball bytes", TARBALL), TARBALL).unwrap();
}

#[test]
fn changed_bytes_are_refused() {
    let (secret, key) = pair();
    let signature = signed(&secret, b"tarball bytes", TARBALL);
    assert!(verify_signed(&key, b"other bytes", &signature, TARBALL).unwrap_err().contains("doesn't verify"));
}

#[test]
fn another_key_is_refused() {
    let (secret, _) = pair();
    let (_, other) = pair();
    let signature = signed(&secret, b"tarball bytes", TARBALL);
    assert!(verify_signed(&other, b"tarball bytes", &signature, TARBALL).is_err());
}

#[test]
fn a_signature_for_another_tarball_is_refused() {
    let (secret, key) = pair();
    let older = signed(&secret, b"tarball bytes", "zig-x86_64-linux-0.16.0.tar.xz");
    let message = verify_signed(&key, b"tarball bytes", &older, TARBALL).unwrap_err();
    assert!(message.contains("is for another file"), "{message}");
}

fn index(url: &str, sha256: &str) -> Value {
    serde_json::json!({"0.17.0": {"x86_64-linux": {"tarball": url, "shasum": sha256, "size": "1"}}})
}

#[test]
fn the_index_must_agree() {
    let url = format!("https://ziglang.org/download/0.17.0/{TARBALL}");
    let sha = "a".repeat(64);
    index_agrees(&index(&url, &sha), "0.17.0", "x86_64-linux", TARBALL, &sha).unwrap();
    let other = "b".repeat(64);
    assert!(index_agrees(&index(&url, &other), "0.17.0", "x86_64-linux", TARBALL, &sha).is_err(), "another SHA-256");
    let renamed = "https://ziglang.org/download/0.17.0/zig-other.tar.xz";
    assert!(index_agrees(&index(renamed, &sha), "0.17.0", "x86_64-linux", TARBALL, &sha).is_err(), "another file");
    assert!(index_agrees(&index(&url, &sha), "0.17.0", "aarch64-macos", TARBALL, &sha).is_err(), "no entry");
}
