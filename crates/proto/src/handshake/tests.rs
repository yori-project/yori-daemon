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
fn the_hello_and_a_refusal_keep_the_encoding_of_every_older_version() {
    // An M2 build's hello with version 3 is what a version 4 one is,
    // but for the number, so a daemon of either build reads it.
    let hello = postcard::to_stdvec(&HelloFrame::Hello { version: 3, name: "a".into() }).unwrap();
    assert_eq!(hello, [0, 3, 1, b'a']);
    // A refusal is versions 1 to 3's `ServerMsg::Error(text)`: either
    // build reads the other's.
    let refused = encode_greeting(&Greeting::Refused("x".into())).unwrap();
    assert_eq!(refused, [10, 1, b'x']);
    assert_eq!(decode_greeting(&[10, 2, b'n', b'o']).unwrap(), Greeting::Refused("no".into()));
    // An M2 daemon's welcome (it accepted a version 1 to 3 hello) isn't
    // a version 4 welcome: a client never mistakes the two.
    assert!(decode_greeting(&[0, 1, 2]).is_err());
}
