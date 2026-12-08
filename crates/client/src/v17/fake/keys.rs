//! Keys typed while a machine isn't answering: queued, merged and sent in order once it heals.

use super::*;

#[tokio::test]
async fn keys_queued_one_at_a_time_while_a_machine_isnt_answering_arrive_merged_and_in_order_once_it_heals() {
    let (core, mut d) = connected().await;
    let opened = attached(&core, &mut d).await;
    core.set_state(MachineState::NotAnswering);
    let typed: Vec<u8> = (0..5000).map(|i| b'a' + (i % 26) as u8).collect();
    for key in &typed {
        opened.commands.send(Command::Input(Bytes::copy_from_slice(&[*key]))).await.unwrap();
    }
    all_taken(&opened).await;
    // Nothing goes while it isn't answering: the keys wait, merged.
    let early = d.next_within(Duration::from_millis(300)).await;
    assert!(!matches!(early, Some((_, ClientMsg::Input(_)))), "{early:?}");

    core.set_state(online());
    let got = terminal_messages(&mut d, |got| keys_in(got).len() >= typed.len()).await;
    assert_eq!(keys_in(&got), typed, "every key, in order");
    assert_eq!(got.len(), 1, "5,000 keys in one message");
    // Typing goes on as before: each input as it came, never merged while
    // it answers (where one write ends matters to a terminal).
    for key in [&b"\x03"[..], b"stty sane\r", b"echo after\r"] {
        opened.commands.send(Command::Input(Bytes::copy_from_slice(key))).await.unwrap();
    }
    let after = terminal_messages(&mut d, |got| got.len() == 3).await;
    let input = |b: &'static [u8]| ClientMsg::Input(Bytes::from_static(b));
    assert_eq!(after, [input(b"\x03"), input(b"stty sane\r"), input(b"echo after\r")]);
}

#[tokio::test]
async fn merged_keys_keep_their_place_among_other_calls_and_a_full_message_goes_at_once() {
    let (core, mut d) = connected().await;
    let opened = attached(&core, &mut d).await;
    core.set_state(MachineState::NotAnswering);
    let send = |c: Command| opened.commands.send(c);
    send(Command::Input(Bytes::from_static(b"a"))).await.unwrap();
    send(Command::Input(Bytes::from_static(b"b"))).await.unwrap();
    send(Command::Take).await.unwrap();
    send(Command::Input(Bytes::from_static(b"c"))).await.unwrap();
    // A message as big as one may be can't grow: it goes into the outage
    // (after `c`, which can't go in it), never cut.
    let paste = Bytes::from(vec![b'p'; MERGED_INPUT]);
    send(Command::Input(paste.clone())).await.unwrap();
    send(Command::Input(Bytes::from_static(b"d"))).await.unwrap();
    all_taken(&opened).await;
    let during = terminal_messages(&mut d, |got| got.len() == 4).await;
    let [ClientMsg::Input(ab), ClientMsg::TakeControl { .. }, ClientMsg::Input(c), ClientMsg::Input(p)] = &during[..]
    else {
        panic!("{during:?}")
    };
    assert_eq!((&ab[..], &c[..], p), (&b"ab"[..], &b"c"[..], &paste));
    assert_eq!(d.next_within(Duration::from_millis(300)).await.map(|m| m.1), None, "the rest waits");

    core.set_state(online());
    let healed = terminal_messages(&mut d, |got| !got.is_empty()).await;
    assert_eq!(healed, [ClientMsg::Input(Bytes::from_static(b"d"))]);
}

#[test]
fn keys_merge_up_to_8_kib_a_message_and_a_bigger_input_goes_whole_alone() {
    let mut keys = attachment::Keys::default();
    for _ in 0..20_000 {
        keys.push(b"k");
    }
    let lens = |v: Vec<Bytes>| v.iter().map(Bytes::len).collect::<Vec<_>>();
    assert_eq!(lens(keys.full()), [MERGED_INPUT, MERGED_INPUT]);
    assert_eq!(lens(keys.all()), [20_000 - 2 * MERGED_INPUT]);
    keys.push(b"x");
    keys.push(&vec![b'p'; MERGED_INPUT + 1]);
    keys.push(b"y");
    assert_eq!(lens(keys.all()), [1, MERGED_INPUT + 1, 1]);
    assert!(keys.is_empty() && keys.full().is_empty());
    // Nothing after a signal key joins its message (a terminal throws away
    // what follows one in the same write), and that message can go at once.
    for key in [&b"ab"[..], b"\x03", b"cd", b"\x1a", b"e"] {
        keys.push(key);
    }
    let texts = |v: Vec<Bytes>| v.iter().map(|b| b.to_vec()).collect::<Vec<_>>();
    assert_eq!(texts(keys.full()), [b"ab\x03".to_vec(), b"cd\x1a".to_vec()]);
    keys.push(b"\x1c");
    assert_eq!(texts(keys.full()), [b"e\x1c".to_vec()]);
    keys.push(b"f");
    assert_eq!(texts(keys.all()), [b"f".to_vec()], "a new message after it");
}
