//! The sessions' tests: names and ids, addresses, terminals started,
//! exited, trimmed and removed, members, and taking a terminal private.

use super::begin::clean_name;
use super::*;
use crate::terminal::{FirstScreen, InHolder, Place, Terminal};
use anyhow::bail;
use std::path::Path;
use std::sync::Arc;
use yori_proto::id_address;

/// A terminal at `place`, in no holder: enough for naming and lookups.
fn terminal(place: Place) -> Arc<Terminal> {
    let link = crate::link::Link::unanswered(
        yori_proto::holder::Hello::new("0.0.0", "test"),
        std::path::PathBuf::from("/nonexistent.sock"),
    );
    let screen = crate::terminal::new_screen(80, 24).unwrap();
    Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link, id: 1 },
        FirstScreen::fresh(screen),
    )
}

fn start_new(s: &mut Sessions, base: &str, name: Option<&str>) -> Arc<Terminal> {
    let t = terminal(s.begin_new(base, name).unwrap());
    s.started(t.clone());
    t
}

fn start_in(s: &mut Sessions, id: u64, name: Option<&str>) -> Arc<Terminal> {
    let t = terminal(s.begin_in(id, name).unwrap());
    s.started(t.clone());
    t
}

/// The listed sessions (those with terminals), in order.
fn listed(s: &Sessions) -> Vec<&Session> {
    s.iter().filter(|s| !s.terminals.is_empty()).collect()
}

fn names(s: &Sessions) -> Vec<String> {
    listed(s).into_iter().map(|i| i.name.clone()).collect()
}

#[test]
fn a_session_is_named_after_its_folder_made_unique() {
    let mut s = Sessions::default();
    let a = start_new(&mut s, "api", None);
    start_new(&mut s, "api", None);
    start_new(&mut s, "api", None);
    assert_eq!(names(&s), ["api", "api-2", "api-3"]);
    // A folder's name is made one a session can have.
    start_new(&mut s, "#odd/name", None);
    assert_eq!(names(&s)[3], "odd-name");
    // Once api is gone, the next one from that folder takes it again.
    assert!(s.remove(&a));
    start_new(&mut s, "api", None);
    assert_eq!(names(&s), ["api-2", "api-3", "odd-name", "api"]);
}

#[test]
fn terminals_are_numbered_in_start_order_and_addressed_by_name_number_or_id() {
    let mut s = Sessions::default();
    let one = start_new(&mut s, "pair", None);
    let id = one.session();
    let two = start_in(&mut s, id, Some("tests"));
    let three = start_in(&mut s, id, None);
    let all = |_| true;
    assert!(Arc::ptr_eq(&s.resolve("pair/1", all).unwrap(), &one));
    assert!(Arc::ptr_eq(&s.resolve("pair/tests", all).unwrap(), &two));
    assert!(Arc::ptr_eq(&s.resolve("pair/2", all).unwrap(), &two));
    assert!(Arc::ptr_eq(&s.resolve("pair/3", all).unwrap(), &three));
    // By id: a terminal's alone, a session's in place of its name.
    assert!(Arc::ptr_eq(&s.resolve(&id_address(two.id()), all).unwrap(), &two));
    assert!(Arc::ptr_eq(&s.resolve(&format!("{}/3", id_address(id)), all).unwrap(), &three));
    assert!(s.resolve(&id_address(id), all).unwrap_err().to_string().contains("has 3 terminals"));
    assert!(s.resolve("#0123456789abcdef", all).unwrap_err().to_string().starts_with("no terminal or session"));
    // With several, the session alone names none of them.
    let e = s.resolve("pair", all).unwrap_err().to_string();
    assert_eq!(e, "session pair has 3 terminals, so say which one: pair/1, pair/tests, pair/3");
    assert!(s.resolve("pair/9", all).unwrap_err().to_string().starts_with("no terminal \"pair/9\""));
    assert!(s.resolve("other/1", all).unwrap_err().to_string().starts_with("no session called"));
    // Numbers are never reused: after 3 ends, the next is 4.
    s.remove(&three);
    assert_eq!(start_in(&mut s, id, None).number(), 4);
    // Names are unique in the session, and never numbers or ids.
    assert!(s.begin_in(id, Some("tests")).unwrap_err().to_string().contains("already has a terminal"));
    assert!(s.begin_in(id, Some("12")).unwrap_err().to_string().contains("can't be a number"));
    assert!(s.begin_in(id, Some("#ab")).unwrap_err().to_string().contains("reads as an id"));
    assert!(s.begin_new("x", Some("a/b")).unwrap_err().to_string().contains("can't have a /"));
}

#[test]
fn with_one_terminal_the_session_alone_names_it() {
    let mut s = Sessions::default();
    let t = start_new(&mut s, "solo", Some("main"));
    assert!(Arc::ptr_eq(&s.resolve("solo", |_| true).unwrap(), &t));
    assert_eq!(t.address(), "solo/main");
}

#[test]
fn a_session_nobody_may_see_is_refused_as_if_it_didnt_exist() {
    let mut s = Sessions::default();
    let t = start_new(&mut s, "secret", None);
    let id = t.session();
    let hidden = |s: u64| s != id;
    let e = s.resolve("secret/1", hidden).unwrap_err().to_string();
    assert_eq!(e, s.resolve("missing/1", hidden).unwrap_err().to_string().replace("missing", "secret"));
    // By id too: its terminal's, and its own.
    let missing = s.resolve("#0123456789abcdef", hidden).unwrap_err().to_string();
    for by_id in [id_address(t.id()), id_address(id)] {
        let e = s.resolve(&by_id, hidden).unwrap_err().to_string();
        assert_eq!(e, missing.replace("#0123456789abcdef", &by_id));
    }
    assert!(listed(&s).iter().all(|s| !hidden(s.id)));
    assert!(s.find("secret", hidden).is_err());
    assert!(s.find(&id_address(id), hidden).is_err());
}

#[test]
fn a_session_with_no_terminals_left_is_removed() {
    let mut s = Sessions::default();
    let a = start_new(&mut s, "pair", None);
    let id = a.session();
    let b = start_in(&mut s, id, None);
    s.remove(&a);
    assert!(s.get(id).is_some(), "it still has a terminal");
    // A terminal being started keeps it, even with none left.
    let place = s.begin_in(id, None).unwrap();
    s.remove(&b);
    assert!(s.get(id).is_some(), "a terminal is starting in it");
    assert!(names(&s).is_empty(), "but it isn't listed with no terminals");
    s.abandoned(place.session, place.id);
    assert!(s.get(id).is_none());
    // And a new session's first terminal that fails to start leaves nothing.
    let place = s.begin_new("doomed", None).unwrap();
    s.abandoned(place.session, place.id);
    assert!(s.named("doomed").is_none());
}

#[test]
fn adopted_terminals_go_back_where_their_records_say() {
    let mut s = Sessions::default();
    s.reserve([7, 99, 1001, 1002, 1003]);
    let kept = |session, name: &str, rank, id, number, terminal: Option<&str>| Kept {
        session,
        session_name: name.into(),
        rank,
        id,
        number,
        name: terminal.map(str::to_string),
    };
    let a = terminal(s.begin_adopted(Some(&kept(7, "api", 5, 1001, 3, Some("tests"))), "api/tests").0);
    s.started(a.clone());
    let b = terminal(s.begin_adopted(Some(&kept(7, "api", 5, 1002, 1, None)), "api/1").0);
    s.started(b.clone());
    // Started before api: listed before it, whatever order it comes back in.
    let w = terminal(s.begin_adopted(Some(&kept(99, "web", 2, 1003, 1, None)), "web/1").0);
    s.started(w.clone());
    // Without a record (an M2 build's terminal): a session of its own, after them.
    let c = terminal(s.begin_adopted(None, "build").0);
    s.started(c.clone());
    let list = listed(&s);
    assert_eq!(list.iter().map(|i| i.id).take(2).collect::<Vec<_>>(), [99, 7]);
    assert_eq!(list[1].terminals.iter().map(|t| t.number()).collect::<Vec<_>>(), [1, 3], "in start order");
    assert_eq!((a.address(), a.id(), b.id()), ("api/tests".to_string(), 1001, 1002), "ids kept");
    assert_eq!(c.address(), "build/1");
    assert!(![7, 99, 1001, 1002, 1003].contains(&c.session()), "nothing new takes a kept id");
    assert!(![7, 99, 1001, 1002, 1003].contains(&c.id()));
    // The next terminal there is numbered after them all.
    assert_eq!(s.begin_in(7, None).unwrap().number, 4);
}

#[test]
fn ids_are_opaque_and_new_sessions_come_after_in_listings() {
    let mut s = Sessions::default();
    let ts: Vec<Arc<Terminal>> = ["s0", "s1", "s2"].iter().map(|b| start_new(&mut s, b, None)).collect();
    assert_eq!(names(&s), ["s0", "s1", "s2"], "in the order they started");
    let mut ids: Vec<u64> = ts.iter().flat_map(|t| [t.session(), t.id()]).collect();
    // Not counts: 64 random bits each (two of them a step apart would be
    // a one-in-2^64 chance), and never one id for two things.
    assert!(ids.windows(2).all(|w| w[1].wrapping_sub(w[0]) != 1), "{ids:?}");
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 6);
}

#[test]
fn ending_a_whole_session_is_decided_all_or_none_and_never_while_one_starts() {
    let mut s = Sessions::default();
    let a = start_new(&mut s, "pair", None);
    let id = a.session();
    start_in(&mut s, id, None);
    assert_eq!(s.ending_all(id, |_| Ok(())).unwrap().len(), 2);
    // One refused refuses them all.
    let one_refused = s.ending_all(id, |t| if t.number() == 2 { bail!("not yours") } else { Ok(()) });
    assert_eq!(one_refused.unwrap_err().to_string(), "not yours");
    // One being started would be left out: refused until it has started.
    let place = s.begin_in(id, None).unwrap();
    let e = s.ending_all(id, |_| Ok(())).unwrap_err().to_string();
    assert!(e.contains("being started"), "{e}");
    s.started(terminal(place));
    assert_eq!(s.ending_all(id, |_| Ok(())).unwrap().len(), 3);
}

#[test]
fn the_automatic_name_is_the_repository_else_the_folder() {
    let dir = std::env::temp_dir().join(format!("yori-names-{}", std::process::id()));
    let inner = dir.join("api").join("src").join("deep");
    std::fs::create_dir_all(&inner).unwrap();
    assert_eq!(automatic_base(Some(&inner)), "deep");
    std::fs::create_dir(dir.join("api").join(".git")).unwrap();
    assert_eq!(automatic_base(Some(&inner)), "api");
    assert_eq!(automatic_base(Some(Path::new("/"))), "session");
    assert_eq!(automatic_base(None), "session");
    assert_eq!(clean_name("a\u{7}b/c"), "ab-c");
    assert_eq!(clean_name("##"), "session");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Tab 500 kept unseen, as a later release wrote it: a pane of `terminal`
/// beside a part of a later kind.
fn kept_tab_showing(terminal: u64) -> crate::structure::body::KeptTabs {
    use crate::structure::body::{self, later};
    let parts = [later::split(501, 1, 5000, 502, 503), later::pane(502, terminal, &[]), later::later_part(503)];
    let read = body::read(&later::body(&[later::session(7, &[later::tab(500, &parts, &[])])], &[], &[])).unwrap();
    read.file.sessions[0].1.kept.clone()
}

#[test]
fn a_session_keeps_its_tabs_kept_unseen_until_its_structure_goes() {
    use yori_proto::{Arrange, Part, Role, Tab};
    let mut s = Sessions::default();
    let one = start_new(&mut s, "api", None);
    let id = one.session();
    let two = start_in(&mut s, id, None);
    s.set_shared([id].into());
    let kept = kept_tab_showing(two.id());
    s.by_id.get_mut(&id).unwrap().kept_tabs = kept.clone();
    let written =
        |s: &Sessions| s.structure_file().0.sessions.into_iter().map(|(id, tabs)| (id, tabs.shown, tabs.kept));
    assert_eq!(written(&s).collect::<Vec<_>>(), [(id, vec![], kept.clone())], "only kept tabs: written");
    let listed = |s: &Sessions| s.by_id[&id].shape(&None, true).structure.kept_unseen;
    assert_eq!(listed(&s), 1, "its listing counts the tab kept unseen");
    // Its first tabs from its owner, which can't show what a kept tab does.
    let owner = |_: &str| Ok(Role::Owner);
    let tab = |terminal| Tab { id: 100, parts: vec![Part::Pane { id: 101, terminal }] };
    let refused = s.arrange(id, &Arrange::Begin { tabs: vec![tab(two.id())] }, "desktop", owner).unwrap_err();
    assert!(refused.to_string().contains("in a pane of a later release's tab"), "{refused}");
    s.arrange(id, &Arrange::Begin { tabs: vec![tab(one.id())] }, "desktop", owner).unwrap();
    // Its last tab shown closed: the kept one stays.
    s.arrange(id, &Arrange::CloseTab { tab: 100 }, "desktop", owner).unwrap();
    assert_eq!(written(&s).collect::<Vec<_>>(), [(id, vec![], kept)], "closing every tab shown");
    // Gone solo: its structure goes, kept tabs too, and the next write
    // carries nothing of its entry, until one has.
    s.set_shared(BTreeSet::new());
    assert_eq!(written(&s).count(), 0);
    assert_eq!(listed(&s), 0);
    let (file, mark) = s.structure_file();
    assert_eq!(file.dropped, [id].into());
    s.structure_written(mark);
    assert!(s.structure_file().0.dropped.is_empty());
}

#[test]
fn a_session_kept_whole_is_listed_read_only_saying_why_and_every_edit_is_refused_so() {
    use yori_proto::{Arrange, Role};
    let mut s = Sessions::default();
    let id = start_new(&mut s, "api", None).session();
    s.set_shared([id].into());
    s.by_id.get_mut(&id).unwrap().kept_tabs = crate::structure::body::KeptTabs::of_whole(&[]);
    let structure = s.by_id[&id].shape(&None, true).structure;
    let why = "api's tabs are a later release's: they are kept as they are";
    assert_eq!((structure.read_only.as_deref(), structure.kept_unseen), (Some(why), 1));
    let owner = |_: &str| Ok(Role::Owner);
    let refused = s.arrange(id, &Arrange::CloseTab { tab: 1 }, "desktop", owner).unwrap_err();
    assert_eq!(refused.to_string(), why);
}

#[test]
fn a_removed_sessions_tabs_wait_until_it_is_known_to_have_ended() {
    let mut s = Sessions::default();
    let one = start_new(&mut s, "api", None);
    let id = one.session();
    s.set_shared([id].into());
    let kept = kept_tab_showing(one.id());
    s.by_id.get_mut(&id).unwrap().kept_tabs = kept.clone();
    let written =
        |s: &Sessions| s.structure_file().0.sessions.into_iter().map(|(id, tabs)| (id, tabs.kept)).collect::<Vec<_>>();
    // Its last terminal removed, it may still be there (a later
    // release's): its tabs are written back as they were.
    s.remove(&one);
    assert!(s.get(id).is_none());
    assert_eq!(written(&s), [(id, kept)], "its tabs went with it");
    // Once it ended, they go.
    s.forget_waiting_tabs(id);
    assert_eq!(written(&s), []);
    assert_eq!(s.structure_file().0.dropped, [id].into());
}

#[test]
fn while_which_sessions_are_shared_isnt_known_no_sessions_tabs_are_dropped() {
    use crate::structure::body::{SessionTabs, StructureFile};
    use yori_proto::{Arrange, Role};
    let mut s = Sessions::default();
    let one = start_new(&mut s, "api", None);
    let id = one.session();
    let tabs = |terminal| SessionTabs { shown: vec![], kept: kept_tab_showing(terminal) };
    let file =
        StructureFile { sessions: vec![(7, tabs(1)), (8, tabs(2))], pins: Default::default(), dropped: [].into() };
    s.kept_structure(file);
    assert_eq!(s.take_dropped_solo(), 0, "none dropped as solo");
    assert_eq!(s.waiting_tabs.keys().copied().collect::<Vec<_>>(), [7, 8]);
    assert!(!s.is_shared(id), "never said to be shared");
    let refused = s.arrange(id, &Arrange::CloseTab { tab: 1 }, "desktop", |_| Ok(Role::Owner)).unwrap_err();
    assert_eq!(refused.to_string(), "who api is shared with can't be read now: its tabs are kept as they are");

    // Known, a solo session's tabs go.
    s.set_shared([7].into());
    assert_eq!(s.waiting_tabs.keys().copied().collect::<Vec<_>>(), [7]);
}

/// A removal names who removed it only when it removes something: a
/// second `Remove` of the same terminal, which lost the race, leaves no
/// remover behind.
#[test]
fn a_removal_that_finds_nothing_to_remove_keeps_no_remover() {
    let mut s = Sessions::with_events(crate::events::Events::new());
    let a = start_new(&mut s, "api", None);
    start_in(&mut s, a.session(), None);
    let alice = yori_proto::Person { name: "alice".into(), fingerprint: None, you: true, this_device: false };
    assert!(s.remove_by(&a, alice.clone()));
    assert!(!s.remove_by(&a, alice), "already removed");
    assert_eq!(s.events().removers_held(), 0);
}
