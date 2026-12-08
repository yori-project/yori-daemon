//! What quinn hands a socket to send, as the packets a relay carries one
//! at a time.

use quinn::udp::Transmit;

/// The datagrams in `transmit`: one, or several of one size and a last
/// that may be shorter.
pub(super) fn packets<'a>(transmit: &'a Transmit) -> impl Iterator<Item = &'a [u8]> {
    let size = transmit.segment_size.unwrap_or(transmit.contents.len());
    transmit.contents.chunks(size.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transmit(contents: &[u8], segment_size: Option<usize>) -> Transmit<'_> {
        Transmit { destination: "192.0.2.1:9".parse().unwrap(), ecn: None, contents, segment_size, src_ip: None }
    }

    #[test]
    fn a_transmit_is_one_packet_or_several_of_one_size() {
        let one = transmit(b"abcde", None);
        assert_eq!(packets(&one).collect::<Vec<_>>(), [b"abcde"]);
        let several = transmit(b"abcde", Some(2));
        assert_eq!(packets(&several).collect::<Vec<_>>(), [&b"ab"[..], b"cd", b"e"]);
        let none = transmit(b"", None);
        assert_eq!(packets(&none).count(), 0);
    }
}
