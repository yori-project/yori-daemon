//! A newcomer's history: sealed to
//! the newcomer alone by the device that added it, piece by piece; each
//! message proven, the set and order not.

use crate::support::rogue::{PieceBy, Rogue, piece, seal_to};
use crate::support::{Person, Room, say, text};
use yori_chat::{ChatMessage, Error, Gap, History, MAX_HISTORY_PIECE_BYTES, MAX_TEXT_BYTES, Refusal};

fn refused(why: Refusal) -> Result<u16, Error> {
    Err(Error::Refused(why))
}

#[test]
fn history_reaches_the_newcomer_alone_and_says_which_senders_are_gone() {
    let mut room = Room::new();
    let (ben, cy, dee) = (Person::new(), Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);
    let kept = [
        say(&mut room.ana_chat, &mut room.relay, "one", &mut [&mut ben_chat, &mut cy_chat]),
        say(&mut ben_chat, &mut room.relay, "two", &mut [&mut room.ana_chat, &mut cy_chat]),
        say(&mut room.ana_chat, &mut room.relay, "three", &mut [&mut ben_chat, &mut cy_chat]),
    ];
    let removal = room.ana_chat.remove(&ben.key()).unwrap();
    room.relay.take(&removal.commit).unwrap();
    room.ana_chat.receive(&removal.commit).unwrap();
    cy_chat.receive(&removal.commit).unwrap();

    assert_eq!(room.ana_chat.seal_history(&dee.key(), &kept), Err(Error::NotInChat), "before the add");
    let dee_chat = room.let_in(&dee, &mut [&mut cy_chat]);
    let pieces = room.ana_chat.seal_history(&dee.key(), &kept).unwrap();
    assert_eq!(pieces.len(), 1);
    let mut history = History::from(room.ana.key());
    assert_eq!((history.missing(), history.is_complete()), (None, false));
    assert_eq!(dee_chat.open_history(&mut history, &pieces[0]), Ok(0));
    assert!(history.is_complete());
    assert_eq!(history.messages(), kept);
    assert_eq!(history.gaps(), []);
    // Ben's message proves his chat key wrote it; that he was in the
    // chat is Ana's word, and the history says so.
    assert_eq!(history.senders_not_in_chat(), [*ben.home.device()]);

    // Cy is in the chat, and it isn't Cy's to open.
    assert_eq!(cy_chat.open_history(&mut History::from(room.ana.key()), &pieces[0]), refused(Refusal::Unreadable));
    assert_eq!(dee_chat.open_history(&mut history, b"no piece"), refused(Refusal::Malformed));
}

#[test]
fn pieces_come_in_any_order_are_bounded_and_none_is_taken_twice() {
    let mut room = Room::new();
    let ben = Person::new();
    let longest = "x".repeat(MAX_TEXT_BYTES);
    let kept: Vec<ChatMessage> = (0..20).map(|_| room.ana_chat.send(text(&longest)).unwrap().message).collect();
    let ben_chat = room.let_in(&ben, &mut []);

    let pieces = room.ana_chat.seal_history(&ben.key(), &kept).unwrap();
    assert_eq!(pieces.len(), 2, "20 messages of 4 KiB are over one piece");
    // A piece carries who sealed it, its place and a signature, and
    // sealing adds a key and a tag: no more.
    assert!(pieces.iter().all(|piece| piece.len() < MAX_HISTORY_PIECE_BYTES + 256));

    let mut history = History::from(room.ana.key());
    assert_eq!(ben_chat.open_history(&mut history, &pieces[1]), Ok(1));
    assert_eq!((history.missing(), history.is_complete()), (Some(vec![0]), false));
    assert_eq!(ben_chat.open_history(&mut history, &pieces[1]), refused(Refusal::PieceRepeated));
    assert_eq!(ben_chat.open_history(&mut history, &pieces[0]), Ok(0));
    assert_eq!((history.missing(), history.is_complete()), (Some(vec![]), true));
    assert_eq!(history.messages(), kept, "in the adder's order, whatever order the pieces came in");

    // A history of nothing is one piece, so "none yet" and "nothing was
    // said" differ.
    let nothing = room.ana_chat.seal_history(&ben.key(), &[]).unwrap();
    let mut empty = History::from(room.ana.key());
    assert_eq!(ben_chat.open_history(&mut empty, &nothing[0]), Ok(0));
    assert!(empty.is_complete() && empty.messages().is_empty());
    // A piece of another sealing doesn't fit a history under way.
    assert_eq!(ben_chat.open_history(&mut history, &nothing[0]), refused(Refusal::PieceMisplaced));
}

#[test]
fn history_is_taken_only_from_the_device_that_added_the_newcomer() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let kept = [say(&mut ben_chat, &mut room.relay, "ben was here", &mut [&mut room.ana_chat])];
    let cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);

    // Ben is in the chat and seals a history of his own choosing to Cy.
    let bens = ben_chat.seal_history(&cy.key(), &[]).unwrap();
    let mut history = History::from(room.ana.key());
    assert_eq!(cy_chat.open_history(&mut history, &bens[0]), refused(Refusal::NotTheSealerExpected));
    let anas = room.ana_chat.seal_history(&cy.key(), &kept).unwrap();
    assert_eq!(cy_chat.open_history(&mut history, &anas[0]), Ok(0));
    assert_eq!(history.messages(), kept);
    assert_eq!(history.senders_not_in_chat(), []);
}

#[test]
fn a_forged_piece_of_history_is_refused() {
    let mut room = Room::new();
    let (ben, cy, stranger) = (Person::new(), Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let said = say(&mut ben_chat, &mut room.relay, "ben said this", &mut [&mut room.ana_chat]);
    let cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);

    // Ana's client, changed, seals what it likes to Cy; anyone who knows
    // Cy's public key could seal as well as it does.
    let id = room.ana_chat.id().clone();
    let epoch = room.ana_chat.epoch();
    drop(room.ana_chat);
    let rogue_ana = Rogue::with_keys_of(&room.ana).load(&id);
    let ana = &room.ana;
    let by_ana = || PieceBy { signer: ana, named: ana.key(), newcomer: cy.key(), epoch, index: 0, total: 1 };
    let open = |by: PieceBy<'_>, messages: &[Vec<u8>]| {
        let sealed = seal_to(&rogue_ana, &cy.key(), &id, &piece(&by, &id, messages));
        cy_chat.open_history(&mut History::from(ana.key()), &sealed)
    };
    let honest = said.to_bytes();
    let one = std::slice::from_ref(&honest);
    assert_eq!(open(by_ana(), one), Ok(0), "written out by hand as the crate does");

    // A message changed, and Ben's words under Ana's name.
    let mut other_words = honest.clone();
    // Its text's last byte, before its empty origin's length and the signature.
    *other_words.last_chunk_mut::<67>().unwrap().first_mut().unwrap() ^= 1;
    assert_eq!(open(by_ana(), &[other_words]), refused(Refusal::BadSignature));
    let renamed = [&ana.home.device().to_bytes()[..], &honest[yori_chat::IDENTITY_LEN..]].concat();
    assert_eq!(open(by_ana(), &[renamed]), refused(Refusal::BadSignature));

    // Sealed by a device that isn't in the chat, under its own name or
    // Ana's; and a piece Ana signed for Ben, not for Cy.
    let own_name = PieceBy { signer: &stranger, named: stranger.key(), ..by_ana() };
    assert_eq!(open(own_name, one), refused(Refusal::SealerNotInChat));
    let anas_name = PieceBy { signer: &stranger, ..by_ana() };
    assert_eq!(open(anas_name, one), refused(Refusal::SealerNotInChat));
    let for_ben = PieceBy { newcomer: ben.key(), ..by_ana() };
    assert_eq!(open(for_ben, one), refused(Refusal::SealerNotInChat));

    // A place that can't be: past the total, or of an epoch to come.
    assert_eq!(open(PieceBy { index: 1, ..by_ana() }, &[]), refused(Refusal::PieceMisplaced));
    assert_eq!(open(PieceBy { epoch: epoch + 1, ..by_ana() }, &[]), refused(Refusal::PieceMisplaced));
}

#[test]
fn a_hole_in_the_history_is_reported_and_a_cut_at_the_end_is_not() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let anas: Vec<ChatMessage> = ["a0", "a1", "a2", "a3"]
        .iter()
        .map(|words| say(&mut room.ana_chat, &mut room.relay, words, &mut [&mut ben_chat]))
        .collect();
    let bens = say(&mut ben_chat, &mut room.relay, "b0", &mut [&mut room.ana_chat]);
    let cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);

    let with_a_hole = [anas[0].clone(), bens.clone(), anas[3].clone()];
    let pieces = room.ana_chat.seal_history(&cy.key(), &with_a_hole).unwrap();
    let mut history = History::from(room.ana.key());
    cy_chat.open_history(&mut history, &pieces[0]).unwrap();
    assert_eq!(history.messages(), with_a_hole, "a hole refuses nothing");
    assert_eq!(history.gaps(), [Gap { sender: *room.ana.home.device(), after: 0, missing: 2 }]);

    let cut_short = [anas[0].clone(), anas[1].clone(), bens];
    assert_eq!(yori_chat::gaps(&cut_short), []);
    assert_eq!(yori_chat::gaps(&anas), []);
}

#[test]
fn history_no_longer_opens_once_the_newcomer_has_committed() {
    let mut room = Room::new();
    let ben = Person::new();
    let kept = [room.ana_chat.send(text("before ben")).unwrap().message];
    let mut ben_chat = room.let_in(&ben, &mut []);
    let pieces = room.ana_chat.seal_history(&ben.key(), &kept).unwrap();
    assert_eq!(ben_chat.open_history(&mut History::from(room.ana.key()), &pieces[0]), Ok(0));

    let renewal = ben_chat.commit().unwrap();
    room.relay.take(&renewal.commit).unwrap();
    ben_chat.receive(&renewal.commit).unwrap();
    assert_eq!(ben_chat.open_history(&mut History::from(room.ana.key()), &pieces[0]), refused(Refusal::Unreadable));
}
