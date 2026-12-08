//! Tests of machines nearby: records, the harness's LAN, watches and the one
//! mDNS looking.

use super::mdns::{Mdns, MdnsState};
use super::*;

fn record() -> Record {
    Record {
        name: "studio".into(),
        fingerprint: Fingerprint([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e]),
        port: 4710,
        tag: None,
    }
}

#[test]
fn a_record_is_written_and_read_back_and_nothing_else_reads_as_one() {
    let r = record();
    let props = r.properties();
    assert_eq!(props, [("n".to_string(), "studio".to_string()), ("fp".to_string(), "4f2c91d077aba91e".to_string())]);
    let get = |k: &str| props.iter().find(|(p, _)| p == k).map(|(_, v)| v.as_str());
    assert_eq!(Record::read(get("n").unwrap(), get("fp").unwrap(), 4710, get("t")), Some(r.clone()));
    let tagged = Record { tag: Some(0xbeef), ..r.clone() };
    assert_eq!(Record::read("studio", "4f2c91d077aba91e", 4710, Some("beef")), Some(tagged.clone()));
    assert_eq!(LanRecord::from(&tagged).read(), Some(tagged));
    // Malformed or oversized: ignored.
    for (name, fp, port, tag) in [
        ("studio", "4f2c91d077aba91", 4710, None),
        ("studio", "4F2C91D077ABA91E", 4710, None),
        ("studio", "4f2c91d077aba91ex", 4710, None),
        ("studio", "4f2c91d077aba91e", 0, None),
        ("studio", "4f2c91d077aba91e", 4710, Some("beefy")),
        ("studio", "4f2c91d077aba91e", 4710, Some("zzzz")),
        ("", "4f2c91d077aba91e", 4710, None),
        (" studio", "4f2c91d077aba91e", 4710, None),
        ("stu\u{7}dio", "4f2c91d077aba91e", 4710, None),
    ] {
        assert_eq!(Record::read(name, fp, port, tag), None, "{name:?} {fp:?} {port} {tag:?}");
    }
    let long = "a".repeat(MAX_NAME + 1);
    assert_eq!(Record::read(&long, "4f2c91d077aba91e", 4710, None), None);
}

#[test]
fn a_lan_message_round_trips_and_an_oversized_or_strange_one_is_ignored() {
    let msgs = [
        LanMsg::Announce(LanRecord::from(&record())),
        LanMsg::Withdraw { fp: "4f2c91d077aba91e".into() },
        LanMsg::Browse { fp: "4f2c91d077aba91e".into() },
        LanMsg::Nearby(vec![LanNearby { record: LanRecord::from(&record()), address: "127.0.0.1:5000".into() }]),
        LanMsg::Watch { fp: "4f2c91d077aba91e".into(), id: u64::MAX },
        LanMsg::Unwatch { id: 7 },
        LanMsg::Stopped,
    ];
    for m in msgs {
        assert_eq!(LanMsg::decode(&m.encode()), Some(m));
    }
    assert_eq!(LanMsg::decode(b"{\"shout\":1}"), None);
    assert_eq!(LanMsg::decode(&vec![b' '; MAX_DATAGRAM + 1]), None);
}

#[test]
fn the_harness_lan_is_on_loopback_only() {
    assert!(Lan::test("10.0.0.4:5000".parse().unwrap()).is_err());
    assert!(Lan::test("127.0.0.1:5000".parse().unwrap()).unwrap().is_test());
    assert!(Lan::off().is_off());
}

#[tokio::test]
async fn a_daemon_announces_and_browses_on_the_harness_lan_and_withdraws_when_it_stops() {
    // A stand-in for the harness's LAN: it answers a browse with what
    // it was last told, at an address of its own choosing.
    let lan = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = lan.local_addr().unwrap();
    let studio = Lan::test(at).unwrap();
    studio.announce(Some(record()));
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let (n, _) = lan.recv_from(&mut buf).await.unwrap();
    let Some(LanMsg::Announce(announced)) = LanMsg::decode(&buf[..n]) else { panic!("an announcement") };
    assert_eq!(announced.read(), Some(record()));

    let laptop = Lan::test(at).unwrap();
    let me = Fingerprint([1; 8]);
    let answering = async {
        loop {
            let (n, from) = lan.recv_from(&mut buf).await.unwrap();
            if let Some(LanMsg::Browse { fp }) = LanMsg::decode(&buf[..n]) {
                assert_eq!(fp, me.hex());
                let list = vec![
                    LanNearby { record: announced.clone(), address: "127.0.0.1:5000".into() },
                    // Itself, and a non-loopback address: neither kept.
                    LanNearby {
                        record: LanRecord { fp: me.hex(), ..announced.clone() },
                        address: "127.0.0.1:5001".into(),
                    },
                    LanNearby { record: announced.clone(), address: "10.0.0.4:5000".into() },
                ];
                lan.send_to(&LanMsg::Nearby(list).encode(), from).await.unwrap();
                return;
            }
        }
    };
    let (found, ()) = tokio::join!(laptop.browse(me), answering);
    let found = found.unwrap();
    assert_eq!(found, [Nearby { record: record(), addresses: vec!["127.0.0.1:5000".parse().unwrap()] }]);

    studio.announce(None);
    loop {
        let (n, _) = lan.recv_from(&mut buf).await.unwrap();
        if let Some(LanMsg::Withdraw { fp }) = LanMsg::decode(&buf[..n]) {
            assert_eq!(fp, record().fingerprint.hex());
            break;
        }
    }
}

#[tokio::test]
async fn a_watch_tells_each_machine_as_it_is_found_as_it_changes_and_as_it_goes() {
    let me = Fingerprint([1; 8]);
    let near = |name: &str, f: u8, port: u16| Nearby {
        record: Record { name: name.into(), fingerprint: Fingerprint([f; 8]), port, tag: None },
        addresses: vec![SocketAddr::new("127.0.0.1".parse().unwrap(), port)],
    };
    let known = |list: &[Nearby]| -> Known { list.iter().map(|n| (n.record.fingerprint.0, n.clone())).collect() };
    // What is known when the watch begins is told first; itself never.
    let (looking, reading) = tokio::sync::watch::channel(known(&[near("studio", 2, 5000), near("laptop", 1, 5001)]));
    let mut watch = Watch::new(reading, me, None);
    assert_eq!(watch.next().await, Some(Seen::Found(near("studio", 2, 5000))));
    // Nothing more until something changes.
    assert!(tokio::time::timeout(Duration::from_millis(20), watch.next()).await.is_err());
    // One more is found, and the first announces another port: each
    // told once, the one unchanged not again.
    looking.send(known(&[near("studio", 2, 5002), near("build", 3, 5003)])).unwrap();
    assert_eq!(watch.next().await, Some(Seen::Found(near("studio", 2, 5002))));
    assert_eq!(watch.next().await, Some(Seen::Found(near("build", 3, 5003))));
    looking.send(known(&[near("build", 3, 5003)])).unwrap();
    assert_eq!(watch.next().await, Some(Seen::Gone(Fingerprint([2; 8]))));
    assert!(tokio::time::timeout(Duration::from_millis(20), watch.next()).await.is_err());
    // The looking ends: so does the watch.
    drop(looking);
    assert_eq!(watch.next().await, None);
}

#[tokio::test]
async fn a_watch_on_the_harness_lan_asks_is_told_each_answer_and_takes_its_asking_back() {
    // A stand-in for the harness's LAN: it answers a watch with what
    // the test says, to where the watch came from.
    let lan = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = lan.local_addr().unwrap();
    let laptop = Lan::test(at).unwrap();
    let me = Fingerprint([1; 8]);
    let mut watch = laptop.watch(me).unwrap();
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let (n, from) = lan.recv_from(&mut buf).await.unwrap();
    let Some(LanMsg::Watch { fp, id }) = LanMsg::decode(&buf[..n]) else { panic!("a watch") };
    assert_eq!(fp, me.hex());
    // Nobody yet: nothing is told.
    lan.send_to(&LanMsg::Nearby(Vec::new()).encode(), from).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(50), watch.next()).await.is_err());
    // Studio announces: told at once, with no asking again. Itself and
    // an address off loopback: neither kept.
    let studio = LanRecord::from(&record());
    let list = vec![
        LanNearby { record: studio.clone(), address: "127.0.0.1:5000".into() },
        LanNearby { record: LanRecord { fp: me.hex(), ..studio.clone() }, address: "127.0.0.1:5001".into() },
        LanNearby { record: LanRecord { fp: "00000000000000aa".into(), ..studio }, address: "10.0.0.4:5000".into() },
    ];
    lan.send_to(&LanMsg::Nearby(list.clone()).encode(), from).await.unwrap();
    let found = Nearby { record: record(), addresses: vec!["127.0.0.1:5000".parse().unwrap()] };
    assert_eq!(watch.next().await, Some(Seen::Found(found)));
    // The same answer again tells nothing; without studio, it is gone.
    lan.send_to(&LanMsg::Nearby(list).encode(), from).await.unwrap();
    lan.send_to(&LanMsg::Nearby(Vec::new()).encode(), from).await.unwrap();
    assert_eq!(watch.next().await, Some(Seen::Gone(record().fingerprint)));
    // The LAN says it stopped: the watch ends by itself, and its
    // asking is taken back when it is dropped.
    lan.send_to(&LanMsg::Stopped.encode(), from).await.unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(10), watch.next()).await.expect("the watch didn't end"), None);
    drop(watch);
    loop {
        let (n, _) = lan.recv_from(&mut buf).await.unwrap();
        if let Some(LanMsg::Unwatch { id: gone }) = LanMsg::decode(&buf[..n]) {
            assert_eq!(gone, id);
            break;
        }
    }
    assert!(Lan::off().watch(me).is_err());
}

/// What the responder says of a service a daemon announced as `r`
/// under `instance`: built as it builds one, sent to nobody.
fn service(instance: &str, r: &Record) -> mdns_sd::ResolvedService {
    let props = r.properties();
    mdns_sd::ServiceInfo::new(SERVICE, instance, "yori-test.local.", "127.0.0.1", r.port, props.as_slice())
        .unwrap()
        .as_resolved_service()
}

/// A stand-in for the responder's browse: what the test sends is what
/// it "found", and dropping the sender is the responder going. No
/// responder is started, so nothing is multicast.
type Browse = tokio::sync::mpsc::UnboundedSender<mdns_sd::ServiceEvent>;

fn standing_in(began: &Arc<Mutex<Vec<Browse>>>) -> impl FnOnce(&mut MdnsState) -> Result<BrowseEvents> + use<> {
    let began = began.clone();
    move |_| {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        began.lock().unwrap().push(tx);
        Ok(Box::pin(futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) })))
    }
}

type BrowseEvents = std::pin::Pin<Box<dyn futures_util::Stream<Item = mdns_sd::ServiceEvent> + Send>>;

/// `known` once `ready` holds of it (the looking's task runs beside the test).
async fn until(
    known: &mut tokio::sync::watch::Receiver<Known>,
    ready: impl FnMut(&Known) -> bool,
) -> Vec<(String, Option<u16>)> {
    let now = tokio::time::timeout(Duration::from_secs(10), known.wait_for(ready)).await.expect("not so in 10 s");
    now.expect("the looking ended").values().map(|n| (n.record.name.clone(), n.record.tag)).collect()
}

#[tokio::test]
async fn one_looking_is_shared_by_every_watch_kept_as_the_responder_says_and_stopped_with_the_last() {
    let mdns = Mdns::default();
    let began = Arc::new(Mutex::new(Vec::new()));
    let looking = |m: &Mdns| m.state.lock().unwrap().looking.is_some();
    // The first watch begins the browse; a second shares it.
    let mut first = mdns.watch_with(standing_in(&began)).unwrap();
    let mut second = mdns.watch_with(standing_in(&began)).unwrap();
    assert_eq!(began.lock().unwrap().len(), 1, "one browse for both");
    let browse = began.lock().unwrap()[0].clone();
    let say = |e| browse.send(e).unwrap();

    // Found as it resolves, by both; what isn't a daemon's record is ignored.
    let studio = record();
    say(mdns_sd::ServiceEvent::ServiceResolved(Box::new(service("studio-a", &studio))));
    let stranger = mdns_sd::ServiceInfo::new(SERVICE, "printer", "p.local.", "127.0.0.1", 631, None).unwrap();
    say(mdns_sd::ServiceEvent::ServiceResolved(Box::new(stranger.as_resolved_service())));
    assert_eq!(until(&mut first, |k| !k.is_empty()).await, [("studio".to_string(), None)]);
    assert_eq!(until(&mut second, |k| !k.is_empty()).await, [("studio".to_string(), None)]);
    let found = first.borrow().values().next().unwrap().clone();
    assert_eq!(found.addresses, ["127.0.0.1:4710".parse::<SocketAddr>().unwrap()]);
    // What it announces changed (a key code's tag): kept as it is now.
    let tagged = Record { tag: Some(0xbeef), ..studio.clone() };
    say(mdns_sd::ServiceEvent::ServiceResolved(Box::new(service("studio-a", &tagged))));
    assert_eq!(until(&mut first, |k| k.values().any(|n| n.record.tag.is_some())).await[0].1, Some(0xbeef));
    // It announces under another name: the old service's removal no
    // longer takes it away; the new one's does.
    let renamed = Record { name: "studio2".into(), ..tagged };
    let new = service("studio-b", &renamed);
    let (old_name, new_name) = (service("studio-a", &studio).fullname, new.fullname.clone());
    say(mdns_sd::ServiceEvent::ServiceResolved(Box::new(new)));
    say(mdns_sd::ServiceEvent::ServiceRemoved(SERVICE.into(), old_name));
    let build = Record { name: "build".into(), fingerprint: Fingerprint([7; 8]), ..record() };
    say(mdns_sd::ServiceEvent::ServiceResolved(Box::new(service("build", &build))));
    let now = until(&mut first, |k| k.len() == 2).await;
    assert!(now.contains(&("studio2".to_string(), Some(0xbeef))) && now.contains(&("build".to_string(), None)));
    say(mdns_sd::ServiceEvent::ServiceRemoved(SERVICE.into(), new_name));
    assert_eq!(until(&mut first, |k| k.len() == 1).await, [("build".to_string(), None)]);

    // One watch ends: the looking goes on for the other, and a third shares it.
    drop(second);
    let mut third = mdns.watch_with(standing_in(&began)).unwrap();
    assert_eq!(began.lock().unwrap().len(), 1);
    assert_eq!(until(&mut third, |k| k.len() == 1).await, [("build".to_string(), None)]);
    // The last ends: the looking stops (the browse is let go).
    drop((first, third));
    tokio::time::timeout(Duration::from_secs(10), browse.closed()).await.expect("the browse wasn't stopped");
    assert!(!looking(&mdns));
    // A watch after that begins a browse of its own, knowing of none yet.
    let again = mdns.watch_with(standing_in(&began)).unwrap();
    assert_eq!(began.lock().unwrap().len(), 2);
    assert!(again.borrow().is_empty() && looking(&mdns));
}

#[tokio::test]
async fn when_the_responder_goes_every_watch_ends_and_the_next_one_looks_afresh() {
    let mdns = Mdns::default();
    let began = Arc::new(Mutex::new(Vec::new()));
    let known = mdns.watch_with(standing_in(&began)).unwrap();
    let me = Fingerprint([1; 8]);
    let mut watch = Watch::new(known, me, None);
    let browse = began.lock().unwrap().remove(0);
    browse.send(mdns_sd::ServiceEvent::ServiceResolved(Box::new(service("studio", &record())))).unwrap();
    let found = tokio::time::timeout(Duration::from_secs(10), watch.next()).await.unwrap();
    assert!(matches!(found, Some(Seen::Found(n)) if n.record == record()));
    // The responder goes: the watch ends (it isn't left waiting), and
    // nothing is kept of a looking that is over.
    drop(browse);
    assert_eq!(tokio::time::timeout(Duration::from_secs(10), watch.next()).await.unwrap(), None);
    assert!(mdns.state.lock().unwrap().looking.is_none());
    let again = mdns.watch_with(standing_in(&began)).unwrap();
    assert_eq!(began.lock().unwrap().len(), 1, "a browse of its own");
    assert!(again.borrow().is_empty());
    // A browse that can't begin leaves no looking behind.
    drop(again);
    let other = Mdns::default();
    assert!(other.watch_with(|_| -> Result<BrowseEvents> { bail!("no responder") }).is_err());
    assert!(other.state.lock().unwrap().looking.is_none());
}
