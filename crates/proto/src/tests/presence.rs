use super::*;

#[test]
fn every_owner_is_you_to_an_owner_and_only_itself_to_anyone_else() {
    let p = Presence {
        members: vec![
            Present { role: Role::Owner, ..a_presence().members[0].clone() },
            Present { id: 5, role: Role::Owner, ..a_presence().members[0].clone() },
            a_presence().members[1].clone(),
        ],
        driver: None,
        cols: 80,
        rows: 24,
    };
    assert!(p.is_you(3, 3) && p.is_you(3, 5) && p.is_you(5, 3));
    assert!(!p.is_you(3, 4), "an editor is someone else");
    assert!(p.is_you(4, 4) && !p.is_you(4, 3) && !p.is_you(4, 5), "to an editor, only itself");
    assert!(!same_person(1, false, 2, true) && same_person(1, true, 2, true) && !same_person(1, true, 2, false));
}
