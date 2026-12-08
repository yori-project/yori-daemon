//! Reading a `y1:` address as pairing reads one:
//! the one rule a client (the app's Add a machine) checks pasted text by,
//! never a pattern of its own.

/// Whether `text` is a `y1:` address (a machine's whole key at its home
/// relay, `y1:<key>@relay.example.org`), read as
/// [`crate::Client::pair`] reads one: `Ok` with the relay as a person reads
/// it, or why not, in words that say how one is written. What it says of
/// the key is trusted for nothing: the six digits both people compare
/// decide.
pub fn read_key_address(text: &str) -> Result<String, String> {
    match yori_net::relay::KeyAddress::read(text.trim()) {
        Some(Ok(address)) => Ok(address.relay.shown()),
        Some(Err(why)) => Err(format!("{why:#}")),
        None => Err("that isn't a y1: address: it is y1:, the key's 52 letters, @ and the relay".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_y1_address_reads_as_its_relay_and_anything_else_says_how_one_is_written() {
        let key = yori_net::DeviceKey::generate().unwrap().public();
        assert_eq!(read_key_address(&format!(" y1:{key}@relay.example.org ")), Ok("relay.example.org".into()));
        let pin = format!("sha256:{}", "ab".repeat(32));
        assert_eq!(read_key_address(&format!("y1:{key}@203.0.113.7:8443#{pin}")), Ok("203.0.113.7:8443".into()));
        let not = read_key_address("studio.local").unwrap_err();
        assert!(not.starts_with("that isn't a y1: address"), "{not}");
        assert!(read_key_address("y1:short@relay.example.org").is_err());
    }
}
