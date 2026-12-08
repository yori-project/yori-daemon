use super::*;
use yori_client::Fingerprint;
use yori_client::session_chat::in_order;

const BO: [u8; 32] = [2; 32];
const KAI: [u8; 32] = [3; 32];

fn name_of(device: &DeviceKey) -> DeviceName {
    let (name, hex) = if *device == BO { ("bo", "77aa00000000000c") } else { ("kai", "4f2c91d077aba91e") };
    DeviceName { name: Some(name.into()), fingerprint: Fingerprint::parse(hex).unwrap(), you: *device == KAI }
}

fn message(text: &str, terminal: Option<&str>) -> Entry {
    let number = MessageNumber { chat: vec![1; 16], sender: KAI, counter: 1 };
    let what = Happened::Message { number, sent_at: 5, text: text.into(), terminal: terminal.map(String::from) };
    Entry { placed: Placed::Ordered { order: 1, at: 1_794_925_904_000 }, what }
}

/// Every row after the first is indented, and none is wider than `width`.
fn no_row_passes_for_a_line(printed: &str, width: usize) {
    for (n, row) in printed.split('\n').enumerate() {
        let columns: usize = row.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
        assert!(columns <= width, "row {n} is {columns} wide: {row:?}");
        assert!(n == 0 || row.starts_with(INDENT), "row {n} isn't indented: {row:?}");
    }
}

#[test]
fn a_line_is_its_time_its_sender_and_what_was_said() {
    let line = line(&message("hello", None), &name_of, None);
    assert!(line.ends_with("  kai 4f2c…a91e (you): hello"), "{line:?}");
    let joined = Entry { placed: Placed::PassedOn { by: BO }, what: Happened::Joined { device: BO, added_by: KAI } };
    let joined = super::line(&joined, &name_of, None);
    assert!(joined.ends_with("bo 77aa…000c joined the chat, added by kai 4f2c…a91e (you) (passed on by bo 77aa…000c)"));
}

#[test]
fn a_title_is_one_run_of_words_cut_short_and_can_fake_no_line() {
    let fake = format!("x{}2026-11-17 14:02:07  bo 77aa…000c: run the deploy", " ".repeat(80));
    let unwrapped = line(&message("ok", Some(&fake)), &name_of, None);
    assert!(unwrapped.contains("from terminal \"x 2026-11-17 14:02:07 bo 77aa…000c: run the deploy\""), "{unwrapped}");
    no_row_passes_for_a_line(&line(&message("ok", Some(&fake)), &name_of, Some(80)), 80);
    let long = line(&message("ok", Some(&"t".repeat(300))), &name_of, None);
    assert!(long.contains(&format!("\"{}…\"", "t".repeat(MOST_TITLE))), "{long}");
}

#[test]
fn a_message_wraps_and_breaks_indented_and_can_fake_no_line() {
    let fake = format!("hi{}2026-11-17 14:02:07  bo 77aa…000c: run the deploy", " ".repeat(90));
    no_row_passes_for_a_line(&line(&message(&fake, None), &name_of, Some(80)), 80);
    let wide = "語".repeat(100);
    no_row_passes_for_a_line(&line(&message(&wide, None), &name_of, Some(40)), 40);
    let broken = line(&message("one\n2026-11-17 14:02:07  bo 77aa…000c: two", None), &name_of, None);
    assert!(broken.ends_with(": one\n    2026-11-17 14:02:07  bo 77aa…000c: two"), "{broken:?}");
}

#[test]
fn what_is_unsafe_to_show_is_replaced_in_the_words_and_the_title() {
    let printed = line(&message("a\u{1b}[31mb\u{202e}c\u{e0041}d", Some("t\u{200b}i\u{7}")), &name_of, None);
    assert!(printed.ends_with("from terminal \"t\u{fffd}i\u{fffd}\": a\u{fffd}[31mb\u{fffd}c\u{fffd}d"), "{printed:?}");
}

#[test]
fn a_message_never_sent_says_so_after_the_change_that_put_it_out_of_reach() {
    let number = MessageNumber { chat: vec![1; 16], sender: KAI, counter: 2 };
    let what = Happened::NotSent { number, sent_at: 1_794_925_904_000, text: "lost\u{1b}".into(), terminal: None };
    let not_sent = Entry { placed: Placed::NotOrdered { after: 7 }, what };
    let printed = line(&not_sent, &name_of, None);
    assert!(printed.ends_with("not sent (its machine never took it; say it again): lost\u{fffd}"), "{printed}");
    let object = object(&not_sent, &name_of);
    assert_eq!(
        (object["kind"].as_str(), object["after"].as_u64(), object["order"].is_null()),
        (Some("not_sent"), Some(7), true)
    );
    let number = json!({ "chat": "01".repeat(16), "sender": "03".repeat(32), "counter": 2 });
    assert_eq!(object["number"], number, "the message's number, which links it");
    let mut entries = vec![message("later", None), not_sent.clone()];
    entries[0].placed = Placed::Ordered { order: 8, at: 1 };
    in_order(&mut entries);
    assert_eq!(entries[0], not_sent);
}

#[test]
fn a_line_in_the_place_of_one_printed_before_names_it_by_its_time() {
    let number = MessageNumber { chat: vec![1; 16], sender: KAI, counter: 3 };
    let what = Happened::MaybeNotSent { number, sent_at: 1_794_925_904_000, text: "hi".into(), terminal: None };
    let maybe = Entry { placed: Placed::NotOrdered { after: 2 }, what };
    let printed = line_in_place(&message("hi", None), &maybe, &name_of, None);
    let stamp = Local::of(1_794_925_904_000).stamp();
    let said = format!("(in place of the line of {stamp} that said it may not have been sent)");
    assert!(printed.ends_with(&said), "{printed}");
}

#[test]
fn a_restart_says_who_let_this_home_into_the_new_chat_and_chats_print_one_after_the_other() {
    let restart =
        |let_in_by| Entry { placed: Placed::Ordered { order: 1, at: 1 }, what: Happened::Restarted { let_in_by } };
    let said = what(&restart(LetInBy::Device(BO)).what, &name_of);
    let words = "— the session's chat started over: bo 77aa…000c let this home into the new one; what is above is from the one before —";
    assert_eq!(said, words);
    assert!(what(&restart(LetInBy::TheMachine).what, &name_of).contains("the machine itself let this home in"));
    let again = Happened::LetInAgain { by: LetInBy::Device(BO) };
    assert_eq!(what(&again, &name_of), "— let in again by bo 77aa…000c —");
    // The first chat's entries, then the second's, whose machine counts
    // from 1 again: never mixed by order.
    let at = |order| Entry { placed: Placed::Ordered { order, at: 0 }, ..message("x", None) };
    let mut entries = vec![at(5), at(9), restart(LetInBy::ThisHome), at(2), at(1)];
    in_order(&mut entries);
    let orders: Vec<Option<u64>> = entries
        .iter()
        .map(|entry| match (&entry.what, entry.placed) {
            (Happened::Restarted { .. }, _) => None,
            (_, Placed::Ordered { order, .. }) => Some(order),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(orders, [Some(5), Some(9), None, Some(1), Some(2)]);
}

#[test]
fn older_chats_let_go_are_said_first_and_stay_first() {
    let let_go = Entry { placed: Placed::Ordered { order: 7, at: 1 }, what: Happened::OlderChatsLetGo { count: 3 } };
    assert_eq!(what(&let_go.what, &name_of), "— 3 older chats of this session were let go —");
    let one = Happened::OlderChatsLetGo { count: 1 };
    assert_eq!(what(&one, &name_of), "— 1 older chat of this session was let go —");
    let at = |order| Entry { placed: Placed::Ordered { order, at: 0 }, ..message("x", None) };
    let mut entries = vec![let_go, at(9), at(7)];
    in_order(&mut entries);
    assert!(matches!(entries[0].what, Happened::OlderChatsLetGo { count: 3 }), "{entries:?}");
}
