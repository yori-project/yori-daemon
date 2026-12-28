use super::*;

#[tokio::test]
async fn every_message_round_trips_on_its_channel() {
    let (a, b) = tokio::io::duplex(1 << 16);
    let mut w = writer(a);
    let mut r = reader(b);
    for (channel, m) in every_client_msg() {
        send_on(&mut w, channel, &m).await.unwrap();
        assert_eq!(recv_on::<_, ClientMsg>(&mut r).await.unwrap(), Some((channel, m)));
    }
    for (channel, m) in every_server_msg() {
        send_on(&mut w, channel, &m).await.unwrap();
        assert_eq!(recv_on::<_, ServerMsg>(&mut r).await.unwrap(), Some((channel, m)));
    }
    drop(w);
    assert_eq!(recv_on::<_, ServerMsg>(&mut r).await.unwrap(), None);
}

#[test]
fn requests_go_on_channel_0_and_every_one_has_an_id() {
    for (channel, m) in every_client_msg() {
        // `Instance` goes on channel 0 too, but isn't a request.
        let instance = matches!(m, ClientMsg::Instance { .. });
        assert_eq!(m.is_request(), channel == 0 && !instance, "{m:?}");
        if m.is_request() {
            assert!(m.id().is_some(), "{m:?}");
        }
    }
    assert_eq!(ClientMsg::Input(Bytes::new()).id(), None);
    assert_eq!(ClientMsg::Resize { id: 3, cols: 1, rows: 1 }.id(), Some(3));
    // Its `id` names the client, never a request to answer.
    assert_eq!(ClientMsg::Instance { id: 3 }.id(), None);
    // A report on a terminal's channel, answered by nothing.
    assert_eq!(ClientMsg::Looking { looking: true }.id(), None);
    assert!(!ClientMsg::Looking { looking: true }.is_request());
    // Asks are answered on the terminal's channel, as `TakeControl`.
    for m in [ClientMsg::TurnDown { id: 1, by: 2 }, ClientMsg::CancelAsk { id: 1 }, ClientMsg::AskControl { id: 1 }] {
        assert_eq!((m.id(), m.is_request()), (Some(1), false), "{m:?}");
    }
}

#[test]
fn a_frame_is_its_channel_then_its_message() {
    assert_eq!(encode_on(0, &ClientMsg::Subscribe { id: 1, session: None, after: None }).unwrap(), [0, 0, 1, 0, 0]);
    // 256 is a two-byte varint.
    assert_eq!(encode_on(MAX_CHANNELS, &ClientMsg::Close).unwrap()[..2], [0x80, 0x02]);
    assert!(encode_on(MAX_CHANNELS + 1, &ClientMsg::Close).is_err());
    let past = [postcard::to_stdvec(&(MAX_CHANNELS + 1)).unwrap(), postcard::to_stdvec(&ClientMsg::Close).unwrap()];
    assert!(decode_on::<ClientMsg>(&past.concat()).is_err(), "a channel past the last is refused");
    let mut extra = encode_on(1, &ClientMsg::Close).unwrap();
    extra.push(0);
    assert!(decode_on::<ClientMsg>(&extra).is_err(), "bytes after the message are refused");
    assert!(decode_on::<ClientMsg>(&[]).is_err());
}

#[test]
fn only_terminal_bytes_count_against_credit() {
    assert_eq!(ServerMsg::Output(Bytes::from_static(b"abc")).credited(), 3 + MESSAGE_CREDIT);
    assert_eq!(ServerMsg::Screen(Bytes::from_static(b"ab")).credited(), 2 + MESSAGE_CREDIT);
    assert_eq!(ServerMsg::Output(Bytes::new()).credited(), MESSAGE_CREDIT, "a message costs, empty or not");
    let piece = ServerMsg::History { bytes: Bytes::from_static(b"line"), last: true };
    assert_eq!(piece.credited(), 4 + MESSAGE_CREDIT, "history is credited as output is");
    let attached = ServerMsg::Attached {
        id: 1,
        terminal: "a/1".into(),
        cols: 1,
        rows: 1,
        screen: Bytes::from_static(b"a"),
        terminal_id: Some(1),
    };
    assert_eq!(attached.credited(), 1 + MESSAGE_CREDIT);
    assert_eq!(ServerMsg::Closed.credited(), 0);
    assert_eq!(ServerMsg::Error { id: None, message: "long".repeat(100) }.credited(), 0);
    // A transfer's bytes count too; what ends it, or grants credit, doesn't.
    let out = ServerMsg::ExecOutput { stream: Stream::Stderr, bytes: Bytes::from_static(b"abcd") };
    assert_eq!(out.credited(), 4 + MESSAGE_CREDIT);
    assert_eq!(ServerMsg::Data(Bytes::from_static(b"ab")).credited(), 2 + MESSAGE_CREDIT);
    assert_eq!(ServerMsg::Credit { bytes: 100 }.credited(), 0);
    assert_eq!(ServerMsg::ReadEnded { cut: true }.credited(), 0);
}

#[test]
fn a_transfer_is_ended_by_its_last_message_only() {
    let ends: Vec<bool> = every_server_msg().iter().map(|(_, m)| m.ends_transfer()).collect();
    assert_eq!(ends.iter().filter(|e| **e).count(), 4, "ExecEnded, ReadEnded, Written and Failed");
    assert!(!ServerMsg::Ready { id: 1 }.ends_transfer());
    assert!(ServerMsg::Failed { message: "x".into(), refusal: None }.ends_transfer());
}

#[test]
fn a_shared_redraw_is_sent_without_being_copied_into_the_message() {
    let screen = Bytes::from(vec![b'x'; 1 << 16]);
    let msg = ServerMsg::Screen(screen.clone());
    let ServerMsg::Screen(inside) = msg.clone() else { unreachable!() };
    assert_eq!(inside.as_ptr(), screen.as_ptr(), "the message holds the same bytes");
    // And `Bytes` encodes as `Vec<u8>` did: a length, then the bytes.
    assert_eq!(postcard::to_stdvec(&Bytes::from_static(b"ab")).unwrap(), postcard::to_stdvec(&b"ab".to_vec()).unwrap());
}
