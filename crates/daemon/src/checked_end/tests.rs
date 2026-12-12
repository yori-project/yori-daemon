use super::*;

const KAI: [u8; 32] = [7; 32];
const SAM: [u8; 32] = [9; 32];

fn on(id: u64, person: Person, name: &'static str) -> Connection<'static> {
    let fingerprint = match person {
        Person::Key(key) => Some(yori_net::fingerprint(&key)),
        Person::Owner if name == "laptop" => Some(Fingerprint([1; 8])),
        _ => None,
    };
    Connection { id, person, name, fingerprint }
}

fn watcher(id: PersonId, name: &str) -> Watcher {
    Watcher { id, name: name.into() }
}

#[test]
fn an_owner_counts_their_own_other_connections_one_by_one_and_each_member_once() {
    let alice = Asker { conn: 1, person: Person::Owner, machine: "studio" };
    let counted = counted_on(
        alice,
        [
            on(1, Person::Owner, "alice"),
            on(2, Person::Owner, "laptop"),
            on(3, Person::Key(KAI), "kai"),
            on(4, Person::Owner, "alice"),
            on(5, Person::Key(KAI), "kai"),
            on(6, Person::Key(SAM), "sam"),
        ],
    );
    let kai = PersonId::Member(yori_net::fingerprint(&KAI));
    let sam = PersonId::Member(yori_net::fingerprint(&SAM));
    assert_eq!(
        counted,
        [
            watcher(PersonId::Connection(2), "laptop"),
            watcher(kai, "kai"),
            watcher(PersonId::Connection(4), "studio"),
            watcher(sam, "sam"),
        ],
        "this connection never; the owner's own by device, this machine's socket by the machine's name; kai once"
    );
}

#[test]
fn a_member_counts_this_machines_owners_as_one_person_named_by_the_machine() {
    let kai = Asker { conn: 3, person: Person::Key(KAI), machine: "studio" };
    let counted = counted_on(
        kai,
        [on(1, Person::Owner, "alice"), on(2, Person::Owner, "laptop"), on(3, Person::Key(KAI), "kai")],
    );
    assert_eq!(counted, [watcher(PersonId::Owners, "studio")]);
    assert_eq!(counted_on(kai, [on(5, Person::Key(KAI), "kai")]), [watcher(PersonId::Connection(5), "kai")]);
    let nobody = on(8, Person::Connection(8), "test");
    assert_eq!(counted_as(kai, &nobody), watcher(PersonId::Connection(8), "test"));
}
