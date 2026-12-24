//! The holder protocol's frames, as the docs promise them.

use super::*;
use crate::recv_frame;
use tokio::io::AsyncWriteExt as _;

#[tokio::test]
async fn an_oversized_frame_is_refused_from_its_length() {
    let (mut a, b) = tokio::io::duplex(1 << 16);
    let mut r = reader(b);
    // Only the length is sent: it alone must be enough to refuse.
    a.write_all(&u32::try_from(MAX_FRAME + 1).unwrap().to_be_bytes()).await.unwrap();
    assert!(recv_frame(&mut r).await.is_err());
}

#[tokio::test]
async fn the_largest_frame_is_read() {
    let (mut a, b) = tokio::io::duplex(MAX_FRAME + 4);
    let mut r = reader(b);
    a.write_all(&u32::try_from(MAX_FRAME).unwrap().to_be_bytes()).await.unwrap();
    a.write_all(&vec![0; MAX_FRAME]).await.unwrap();
    assert_eq!(recv_frame(&mut r).await.unwrap().map(|f| f.len()), Some(MAX_FRAME));
}

#[test]
fn a_daemons_hello_lists_registered_holder_capabilities_and_no_instance() {
    let hello = Hello::new("0.1.2", "0123456789ab");
    assert_eq!((hello.instance, hello.pid), (0, std::process::id()));
    assert_eq!(hello.capabilities, crate::capability::HOLDER_PROTOCOL);
}

#[test]
fn a_terminals_command_is_kept_whole_up_to_its_bound_and_cut_at_a_characters_edge_past_it() {
    let short = "é".repeat(MAX_COMMAND / 2);
    assert_eq!(kept_command(short.clone()), short);
    let kept = kept_command(format!("a{short}"));
    assert_eq!(kept, format!("a{}", "é".repeat(MAX_COMMAND / 2 - 1)));
    assert!(kept.len() <= MAX_COMMAND);
}
