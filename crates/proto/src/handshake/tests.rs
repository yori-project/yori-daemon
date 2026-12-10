use super::*;
use crate::{CAPABILITIES, ClientMsg, PROTOCOL_VERSION, reader, send_on, writer};

#[tokio::test]
async fn the_handshake_round_trips() {
    let (a, b) = tokio::io::duplex(1 << 16);
    let mut w = writer(a);
    let mut r = reader(b);
    let hello = Hello { version: PROTOCOL_VERSION, name: "alice".into() };
    send_hello(&mut w, &hello).await.unwrap();
    assert_eq!(recv_hello(&mut r).await.unwrap(), Some(hello));
    let welcome = Greeting::Welcome(Welcome {
        client_id: 9,
        role: Role::Owner,
        capabilities: CAPABILITIES.iter().map(|c| c.to_string()).collect(),
    });
    let refused = Greeting::Refused("protocol 3 is not supported (this daemon speaks 4)".into());
    for g in [welcome, refused] {
        send_greeting(&mut w, &g).await.unwrap();
        assert_eq!(recv_greeting(&mut r).await.unwrap(), Some(g));
    }
    // Anything else first is refused.
    send_on(&mut w, 0, &ClientMsg::Status { id: 1 }).await.unwrap();
    assert!(recv_hello(&mut r).await.is_err());
}

#[test]
fn a_greeting_is_read_from_its_bytes_and_one_cut_short_is_none() {
    assert_eq!(decode_greeting(&[10, 2, b'n', b'o']).unwrap(), Greeting::Refused("no".into()));
    assert!(decode_greeting(&[0, 1, 2]).is_err(), "a welcome too short for one");
}
