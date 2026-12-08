use super::super::SystemNetworks;
use super::super::hearing::Said;
use super::*;
use crate::relay::direct::system_networks::reading::{AddressState, Link, LinkKind};
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

/// A reading of one interface whose carrier is `carrier`, holding
/// `ip`.
fn reading(carrier: u64, ip: [u8; 4]) -> Reading {
    let link = Link { index: 2, name: "eth0".into(), carrier, kind: LinkKind::Physical, master: None, lower: None };
    let address = super::super::reading::Address {
        index: 2,
        ip: IpAddr::from(ip),
        prefix: 24,
        state: AddressState::Preferred,
        port: None,
    };
    Reading { links: vec![link], addresses: vec![address], ..Reading::default() }
}

/// What a test's networks read and say.
struct Given {
    now: Arc<Mutex<Reading>>,
    reads: Arc<AtomicUsize>,
    said: Arc<Mutex<Vec<String>>>,
    words: watch::Sender<Said>,
}

fn given(first: Reading) -> (Given, SystemNetworks, Arc<Looks>) {
    let (now, reads) = (Arc::new(Mutex::new(first)), Arc::new(AtomicUsize::new(0)));
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let (words, heard) = watch::channel(Said::default());
    let (reading, counting, saying) = (now.clone(), reads.clone(), Arc::clone(&said));
    let read = move || {
        counting.fetch_add(1, Ordering::Relaxed);
        Ok(reading.lock().unwrap().clone())
    };
    let say: crate::relay::Log = Arc::new(move |line| saying.lock().unwrap().push(line));
    let routes = Arc::new(crate::relay::direct::system_networks::routes::GivenRoutes::default());
    let (networks, looks) = SystemNetworks::given(read, routes, heard, say);
    (Given { now, reads, said, words }, networks, looks)
}

#[tokio::test(start_paused = true)]
async fn a_thousand_words_a_second_from_the_system_make_at_most_four_looks_a_second() {
    let (given, _networks, looks) = given(reading(1, [192, 0, 2, 7]));
    let mut snapshot = looks.snapshot();
    snapshot.wait_for(Option::is_some).await.unwrap();
    let before = given.reads.load(Ordering::Relaxed);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        given.words.send_modify(|said| said.words += 1);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let looked = given.reads.load(Ordering::Relaxed) - before;
    let least = yori_proto::timers::get().network_look_least;
    assert!(looked as u128 <= 2000 / least.as_millis() + 1, "{looked} looks in two seconds");
    assert!(looked >= 4, "the words woke no look: {looked}");
}

#[tokio::test(start_paused = true)]
async fn a_look_asked_for_is_one_begun_after_it_and_sees_what_changed_since_the_last() {
    let (given, _networks, looks) = given(reading(1, [192, 0, 2, 7]));
    let mut snapshot = looks.snapshot();
    snapshot.wait_for(Option::is_some).await.unwrap();
    assert_eq!(snapshot.borrow_and_update().as_ref().unwrap().number, 1);
    *given.now.lock().unwrap() = reading(1, [192, 0, 2, 8]);
    let start = Instant::now();
    looks.look_now_for(looks.done()).done().await;
    assert!(start.elapsed() < yori_proto::timers::get().direct_addresses_every, "it waited for the timer");
    let seen = snapshot.borrow_and_update().clone().unwrap();
    assert_eq!(seen.number, 2);
    assert!(seen.holding(IpAddr::from([192, 0, 2, 8])).is_some());
}

#[tokio::test(start_paused = true)]
async fn a_snapshot_is_published_only_when_something_changed() {
    let (given, _networks, looks) = given(reading(1, [192, 0, 2, 7]));
    let mut snapshot = looks.snapshot();
    snapshot.wait_for(Option::is_some).await.unwrap();
    snapshot.borrow_and_update();
    for _ in 0..3 {
        looks.look_now_for(looks.done()).done().await;
    }
    assert!(!snapshot.has_changed().unwrap(), "published with nothing changed");
    // A carrier change: a new epoch, unsettled, then settled on its own
    // timer, each published.
    *given.now.lock().unwrap() = reading(3, [192, 0, 2, 7]);
    looks.look_now_for(looks.done()).done().await;
    let changed = snapshot.borrow_and_update().clone().unwrap();
    assert_eq!((changed.number, changed.interfaces[0].settled), (2, false));
    snapshot.changed().await.unwrap();
    assert!(snapshot.borrow().as_ref().unwrap().interfaces[0].settled);
    assert_eq!(given.said.lock().unwrap().as_slice(), ["yori: the network on eth0 changed (carrier)"]);
}

#[tokio::test(start_paused = true)]
async fn networks_that_can_t_be_read_turn_direct_paths_off_said_once_and_on_again_once_they_can_be() {
    let (said, failing) = (Arc::new(Mutex::new(Vec::new())), Arc::new(std::sync::atomic::AtomicBool::new(true)));
    let (saying, fails) = (said.clone(), failing.clone());
    let read = move || match fails.load(Ordering::Relaxed) {
        true => Err(std::io::Error::other("no reading")),
        false => Ok(reading(1, [192, 0, 2, 7])),
    };
    let (_words, heard) = watch::channel(Said::default());
    let say: crate::relay::Log = Arc::new(move |line| saying.lock().unwrap().push(line));
    let routes = Arc::new(crate::relay::direct::system_networks::routes::GivenRoutes::default());
    let (networks, looks) = SystemNetworks::given(read, routes, heard, say);
    let mut snapshot = looks.snapshot();
    // At start: published as unreadable, tracking nothing, once.
    for _ in 0..3 {
        looks.look_now_for(looks.done()).done().await;
    }
    let off = snapshot.borrow_and_update().clone().expect("nothing was published");
    assert!(off.unreadable && off.interfaces.is_empty(), "{off:?}");
    assert_eq!(off.number, 1, "published again with nothing changed");
    assert!(networks.unreadable());
    // Read again: the networks as they are, judged from there.
    failing.store(false, Ordering::Relaxed);
    looks.look_now_for(looks.done()).done().await;
    let on = snapshot.borrow_and_update().clone().unwrap();
    assert!(!on.unreadable && on.holding(IpAddr::from([192, 0, 2, 7])).is_some(), "{on:?}");
    assert!(!networks.unreadable());
    // Mid-run: off again.
    failing.store(true, Ordering::Relaxed);
    looks.look_now_for(looks.done()).done().await;
    assert!(snapshot.borrow_and_update().as_ref().unwrap().unreadable);
    assert!(networks.unreadable());
    let off_line = "yori: direct paths are off: this machine's networks can't be read (no reading); a move is noticed \
                    only when the relay stops answering";
    let on_line = "yori: this machine's networks can be read again: direct paths are on";
    assert_eq!(said.lock().unwrap().as_slice(), [off_line, on_line, off_line]);
}

#[test]
fn a_test_s_listed_addresses_read_as_one_interface_on_the_network_its_file_numbers() {
    let dir = std::env::temp_dir().join(format!("yori-listed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("addresses");
    assert_eq!(listed(&file).unwrap(), Reading::listed(&[], 0), "no file: no address");
    std::fs::write(&file, "127.0.0.1:40001\nnot an address\nnetwork 3\n").unwrap();
    assert_eq!(listed(&file).unwrap(), Reading::listed(&["127.0.0.1:40001".parse().unwrap()], 3));
    std::fs::remove_dir_all(&dir).unwrap();
}
