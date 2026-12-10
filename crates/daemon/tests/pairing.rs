//! Pairing between two daemons over loopback QUIC: a window opened by an owner
//! takes one dialer at a time; both see the same code; both must say yes, and
//! only then is anything recorded (one way by default, both ways with `both`);
//! a no, or no answer in time, records nothing; a second dialer meanwhile is
//! told another pairing is in progress; three failed attempts close the window,
//! and the owner can open another at once; one attempt per source address per
//! spacing; a machine never pairs with itself; and only an owner opens a window
//! or dials. No code ever reaches a log. Every socket is on 127.0.0.1, every
//! home a scratch one, and nothing announces or browses anywhere (the LAN is
//! off).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Config, Daemon, Grant, Launch, Log, SessionGrants, version};
use yori_proto::letter::{Covers, Letter};
use yori_proto::{
    self as proto, ClientMsg, Greeting, Hello, MachineInfo, PROTOCOL_VERSION, PairCode, PairEnd, ServerMsg, TrustInfo,
};

use crate::support;
use support::{eventually, holds};

pub(crate) const WAIT: Duration = Duration::from_secs(30);

pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A daemon on the network (loopback, ports the OS picks), its log kept.
pub(crate) struct Machine {
    pub(crate) daemon: Arc<Daemon>,
    _on: yori_daemon::network::OnTheNetwork,
    pub(crate) log: Arc<Mutex<Vec<String>>>,
    pub(crate) _home: Scratch,
}

impl Machine {
    /// Its daemon gone, as at the end of its process, and its home kept,
    /// for the next daemon there.
    pub(crate) fn gone(self) -> Scratch {
        let Machine { daemon, _on, log, _home } = self;
        drop((daemon, _on, log));
        _home
    }
}

async fn machine(spacing: Duration, answer_time: Duration) -> Machine {
    machine_with(|config| {
        config.pair_spacing = spacing;
        config.pair_answer_time = answer_time;
    })
    .await
}

/// A machine whose config `set` changes first.
async fn machine_with(set: impl FnOnce(&mut Config)) -> Machine {
    machine_in(Scratch::new(), set).await
}

/// A machine in `home`, whose config `set` changes first.
pub(crate) async fn machine_in(home: Scratch, set: impl FnOnce(&mut Config)) -> Machine {
    let mut config = Config::new(Some(home.0.clone()), None, version::info("pairing"), Launch::InProcess, Vec::new());
    config.any_port = true;
    (config.pair_spacing, config.pair_answer_time) = (Duration::ZERO, WAIT);
    set(&mut config);
    let log = Arc::new(Mutex::new(Vec::new()));
    let lines = log.clone();
    config.log = Log::to(move |l| lines.lock().unwrap().push(l.to_string()));
    let daemon = Daemon::start(config).await.unwrap();
    let on = daemon.listen_on_the_network();
    Machine { daemon, _on: on, log, _home: home }
}

/// Machines that take attempts as fast as they come, and give the people
/// all the time a test needs.
async fn quick() -> Machine {
    machine(Duration::ZERO, WAIT).await
}

/// A local-socket client (or one with another grant), with what came on
/// each channel kept until asked for.
pub(crate) struct Local {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
    kept: BTreeMap<u16, Vec<ServerMsg>>,
    /// The attempt each channel's last code was for: what an answer names.
    attempts: BTreeMap<u16, u64>,
    /// What a window said of attempts it turned away or that ended early.
    notices: Vec<String>,
}

impl Local {
    pub(crate) async fn new(m: &Machine) -> Local {
        Local::with(m, Grant::Machine).await
    }

    pub(crate) async fn with(m: &Machine, grant: Grant) -> Local {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(m.daemon.clone().serve(r, w, grant)));
        let (r, w) = tokio::io::split(ours);
        let mut c = Local {
            rd: proto::reader(r),
            wr: proto::writer(w),
            next: 0,
            kept: BTreeMap::new(),
            attempts: BTreeMap::new(),
            notices: Vec::new(),
        };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: "matt".into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut c.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        c
    }

    async fn read(&mut self) -> (u16, ServerMsg) {
        timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut self.rd)).await.expect("nothing came").unwrap().unwrap()
    }

    /// Send `msg` on channel 0: its answer, and the channel it came on.
    pub(crate) async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> (u16, ServerMsg) {
        self.next += 1;
        let id = self.next;
        proto::send_on(&mut self.wr, 0, &msg(id)).await.unwrap();
        loop {
            let (ch, m) = self.read().await;
            if m.id() == Some(id) {
                return (ch, m);
            }
            self.kept.entry(ch).or_default().push(m);
        }
    }

    /// What came on `channel` while asks were answered, not taken yet.
    pub(crate) fn kept(&self, channel: u16) -> Vec<ServerMsg> {
        self.kept.get(&channel).cloned().unwrap_or_default()
    }

    /// The next message on `channel`.
    async fn on(&mut self, channel: u16) -> ServerMsg {
        if let Some(kept) = self.kept.get_mut(&channel).filter(|k| !k.is_empty()) {
            return kept.remove(0);
        }
        loop {
            let (ch, m) = self.read().await;
            if ch == channel {
                return m;
            }
            self.kept.entry(ch).or_default().push(m);
        }
    }

    pub(crate) async fn send(&mut self, channel: u16, msg: ClientMsg) {
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// Open a window: its channel.
    async fn opens_a_window(&mut self) -> u16 {
        match self.ask(|id| ClientMsg::PairOpen { id }).await {
            (ch, ServerMsg::Pairing { pairing, .. }) if ch != 0 => {
                assert_eq!(pairing.window_secs, Some(300));
                ch
            }
            other => panic!("expected a window: {other:?}"),
        }
    }

    /// Dial `at` to pair: the pairing's channel.
    pub(crate) async fn dials(&mut self, at: &str, both: bool) -> u16 {
        let address = at.to_string();
        match self.ask(|id| ClientMsg::PairDial { id, address, key: None, fingerprint: None, both, name: None }).await {
            (ch, ServerMsg::Pairing { pairing, .. }) if ch != 0 => {
                assert_eq!(pairing.window_secs, None);
                ch
            }
            other => panic!("expected a pairing: {other:?}"),
        }
    }

    /// The next message on `channel` but a window's notices (kept, in
    /// `notices`).
    async fn on_skipping_notices(&mut self, channel: u16) -> ServerMsg {
        loop {
            match self.on(channel).await {
                ServerMsg::PairNotice { why } => self.notices.push(why),
                other => return other,
            }
        }
    }

    pub(crate) async fn code_on(&mut self, channel: u16) -> PairCode {
        match self.on_skipping_notices(channel).await {
            ServerMsg::PairCode(c) => {
                self.attempts.insert(channel, c.attempt);
                c
            }
            other => panic!("expected a code: {other:?}"),
        }
    }

    /// The person's answer to the code shown last on `channel`.
    pub(crate) async fn answers(&mut self, channel: u16, yes: bool) {
        let attempt = self.attempts[&channel];
        self.send(channel, ClientMsg::PairConfirm { attempt, yes }).await;
    }

    /// The end of an attempt on `channel`, skipping the other side's yes.
    pub(crate) async fn ended_on(&mut self, channel: u16) -> PairEnd {
        loop {
            match self.on_skipping_notices(channel).await {
                ServerMsg::PairEnded(e) => return e,
                ServerMsg::PairConfirmed => {}
                other => panic!("expected the end: {other:?}"),
            }
        }
    }

    async fn closed_on(&mut self, channel: u16) -> String {
        match self.on_skipping_notices(channel).await {
            ServerMsg::PairClosed { why } => why,
            other => panic!("expected the channel closed: {other:?}"),
        }
    }

    pub(crate) async fn listening(&mut self) -> Vec<String> {
        match self.ask(|id| ClientMsg::Net { id }).await.1 {
            ServerMsg::Net { net, .. } => net.listening,
            other => panic!("{other:?}"),
        }
    }

    async fn trust(&mut self) -> TrustInfo {
        match self.ask(|id| ClientMsg::Trust { id }).await.1 {
            ServerMsg::Trust { trust, .. } => trust,
            other => panic!("{other:?}"),
        }
    }

    pub(crate) async fn machines(&mut self) -> Vec<MachineInfo> {
        match self.ask(|id| ClientMsg::Machines { id }).await.1 {
            ServerMsg::Machines { machines, .. } => machines,
            other => panic!("{other:?}"),
        }
    }

    pub(crate) async fn key(&mut self) -> yori_proto::KeyInfo {
        match self.ask(|id| ClientMsg::Key { id, new: false }).await.1 {
            ServerMsg::Key { key, .. } => key,
            other => panic!("{other:?}"),
        }
    }
}

/// Studio opens a window and the laptop dials it: both clients, the
/// window's channel, the dial's, and where studio listens.
async fn window_and_dialer(studio: &Machine, laptop: &Machine) -> (Local, u16, Local, u16, String) {
    let mut s = Local::new(studio).await;
    assert!(s.listening().await.is_empty(), "nothing to let in yet: no port open");
    let window = s.opens_a_window().await;
    let at = s.listening().await.first().cloned().expect("listening once the window is open");
    let mut l = Local::new(laptop).await;
    let dial = l.dials(&at, false).await;
    (s, window, l, dial, at)
}

#[tokio::test]
async fn both_say_yes_and_the_laptop_is_paired_one_way() {
    let (studio, laptop) = (quick().await, quick().await);
    let (mut s, window, mut l, dial, at) = window_and_dialer(&studio, &laptop).await;
    let (sc, lc) = (s.code_on(window).await, l.code_on(dial).await);
    assert_eq!(sc.code, lc.code, "both screens show the same code");
    let (sk, lk) = (s.key().await, l.key().await);
    let letter = |device, machine_itself| Letter { device, covers: Covers::Every, machine_itself };
    assert_eq!((sc.peer.fingerprint, lc.peer.fingerprint), (lk.fingerprint, sk.fingerprint), "each sees the other");
    assert!(!sc.both && !lc.both);
    s.answers(window, true).await;
    l.answers(dial, true).await;
    // The window names who lets the laptop in: studio's own key, the
    // window opened on its own socket. The dialer, one way, names nobody.
    let PairEnd::Paired { name, fingerprint, let_in_by } = s.ended_on(window).await else { panic!("not paired") };
    assert_eq!((fingerprint, let_in_by), (lk.fingerprint, None));
    assert!(s.closed_on(window).await.starts_with(&format!("paired with {name}")));
    let PairEnd::Paired { name: called, let_in_by, .. } = l.ended_on(dial).await else { panic!("not paired") };
    assert_eq!(let_in_by, Some(sk.key), "the dialer told who let it in");
    l.closed_on(dial).await;

    // Studio lets the laptop in as an owner; the laptop dials studio as
    // one, at the address it dialed. Neither the other way round.
    let st = s.trust().await;
    assert_eq!(st.devices.len(), 1);
    assert_eq!((st.devices[0].key, st.devices[0].added), (lk.key, yori_proto::Added::Pair));
    assert!(s.machines().await.is_empty(), "studio has no entry for dialing back");
    let lm = l.machines().await;
    assert_eq!(lm.len(), 1);
    assert_eq!((lm[0].key, lm[0].name.as_str(), lm[0].addresses.clone()), (sk.key, called.as_str(), vec![at]));
    assert_eq!(lm[0].gives, yori_proto::Gives::Owner);
    assert_eq!(lm[0].let_in, [letter(sk.key, true)], "kept with studio's record: studio's own device");
    assert!(l.trust().await.devices.is_empty(), "the laptop trusts nobody");

    // The window closed with the pairing: nobody else is taken.
    let other = quick().await;
    let mut o = Local::new(&other).await;
    let at = s.listening().await.first().cloned().unwrap();
    let ch = o.dials(&at, false).await;
    let PairEnd::Refused(why) = o.ended_on(ch).await else { panic!("paired with no window") };
    assert!(why.starts_with("nobody is pairing with that machine now"), "{why}");

    // Neither log holds the code, nor anything of either private key; nor does
    // what the people were told.
    for m in [&studio, &laptop] {
        let log = m.log.lock().unwrap().join("\n");
        assert!(!log.contains(&sc.code.0) && !log.contains(&sc.code.shown()), "the code in a log:\n{log}");
        assert!(log.contains("paired with"), "{log}");
        for home in [&studio._home.0, &laptop._home.0] {
            let pem = std::fs::read_to_string(home.join("device.key")).unwrap();
            for line in pem.lines().filter(|l| !l.starts_with('-') && l.len() >= 16) {
                assert!(!log.contains(line), "a private key's PEM in a log:\n{log}");
            }
        }
    }
    let told = format!("{name} {called}");
    assert!(!told.contains(&sc.code.0));
    assert!(!format!("{sc:?}").contains(&sc.code.0), "a PairCode's Debug holds no code");
}

#[tokio::test]
async fn with_both_each_lets_the_other_in() {
    each_lets_the_other_in(quick().await).await;
}

#[tokio::test]
async fn with_both_each_lets_the_other_in_when_the_laptop_speaks_legacy_alone() {
    each_lets_the_other_in(of_0_1_1().await).await;
}

/// A machine whose pairing dials offer `yori-pair` alone, as 0.1.1's do:
/// every pairing it dials is said in legacy.
pub(crate) async fn of_0_1_1() -> Machine {
    machine_with(|config| {
        (config.pair_spacing, config.pair_answer_time) = (Duration::ZERO, WAIT);
        config.pairing_offers = Some(LEGACY_PAIRING);
    })
    .await
}

/// What 0.1.1 offers to pair or join: legacy's name alone.
pub(crate) const LEGACY_PAIRING: &[&[u8]] = &[yori_net::quic::ALPN_PAIR];

/// Studio opens a window and `laptop` pairs with it both ways: each lets
/// the other in, naming who did.
async fn each_lets_the_other_in(laptop: Machine) {
    let studio = quick().await;
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    let mut l = Local::new(&laptop).await;
    let dial = l.dials(&at, true).await;
    assert!(s.code_on(window).await.both, "the window is told it is both ways");
    l.code_on(dial).await;
    l.answers(dial, true).await;
    s.answers(window, true).await;
    let (sk, lk) = (s.key().await, l.key().await);
    // Each names who lets the other in: the laptop's own device asked the
    // dial, studio's opened the window, each on its own socket.
    let PairEnd::Paired { let_in_by, .. } = s.ended_on(window).await else { panic!("not paired") };
    assert_eq!(let_in_by, Some(lk.key));
    let PairEnd::Paired { let_in_by, .. } = l.ended_on(dial).await else { panic!("not paired") };
    assert_eq!(let_in_by, Some(sk.key));
    let letter = |device| Letter { device, covers: Covers::Every, machine_itself: true };
    assert_eq!(l.machines().await.iter().map(|m| m.let_in.clone()).collect::<Vec<_>>(), [vec![letter(sk.key)]]);
    assert_eq!(s.machines().await.iter().map(|m| m.let_in.clone()).collect::<Vec<_>>(), [vec![letter(lk.key)]]);
    assert_eq!(s.trust().await.devices.iter().map(|d| d.key).collect::<Vec<_>>(), [lk.key]);
    assert_eq!(l.trust().await.devices.iter().map(|d| d.key).collect::<Vec<_>>(), [sk.key]);
    assert_eq!(l.machines().await.iter().map(|m| m.key).collect::<Vec<_>>(), [sk.key]);
    // Studio dials the laptop back by its key; it said no address of its
    // own (it listens on loopback only), so none is kept yet.
    let back = s.machines().await;
    assert_eq!(back.iter().map(|m| (m.key, m.gives.clone())).collect::<Vec<_>>(), [(lk.key, yori_proto::Gives::Owner)]);
    // And the laptop listens now: it has someone to let in.
    assert!(!l.listening().await.is_empty());
}

#[tokio::test]
async fn a_no_on_either_side_records_nothing_and_the_window_stays_open() {
    let (studio, laptop) = (quick().await, quick().await);
    let (mut s, window, mut l, dial, at) = window_and_dialer(&studio, &laptop).await;
    let code = s.code_on(window).await;
    l.code_on(dial).await;
    l.answers(dial, true).await;
    s.answers(window, false).await;
    let PairEnd::Refused(why) = s.ended_on(window).await else { panic!("paired") };
    assert_eq!(why, "the codes didn't match: nothing was paired");
    let PairEnd::Refused(why) = l.ended_on(dial).await else { panic!("paired") };
    assert_eq!(why, "the codes didn't match: nothing was paired");
    for m in [&studio, &laptop] {
        let log = m.log.lock().unwrap().join("\n");
        assert!(!log.contains(&code.code.0), "a refused pairing's code in a log:\n{log}");
    }
    assert!(s.trust().await.devices.is_empty() && l.machines().await.is_empty(), "nothing recorded");

    // The laptop's person says no this time: the same.
    let dial = l.dials(&at, false).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    s.answers(window, true).await;
    l.answers(dial, false).await;
    assert!(matches!(s.ended_on(window).await, PairEnd::Refused(_)));
    assert!(matches!(l.ended_on(dial).await, PairEnd::Refused(_)));
    assert!(s.trust().await.devices.is_empty() && l.machines().await.is_empty(), "nothing recorded");
    assert!(s.machines().await.is_empty() && l.trust().await.devices.is_empty());
}

#[tokio::test]
async fn nobody_answering_in_time_refuses_on_both_sides() {
    // Only studio's time runs out: the laptop's yes is in its own time
    // however late a loaded machine makes it, so studio decides the end.
    let studio = machine(Duration::ZERO, Duration::from_millis(500)).await;
    let laptop = quick().await;
    let (mut s, window, mut l, dial, _) = window_and_dialer(&studio, &laptop).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    l.answers(dial, true).await;
    let PairEnd::Refused(why) = s.ended_on(window).await else { panic!("paired") };
    assert_eq!(why, "the codes weren't confirmed in time: nothing was paired");
    assert!(matches!(l.ended_on(dial).await, PairEnd::Refused(_)));
    assert!(s.trust().await.devices.is_empty() && l.machines().await.is_empty());
}

#[tokio::test]
async fn a_second_dialer_is_told_another_pairing_is_in_progress() {
    let (studio, laptop, desk) = (quick().await, quick().await, quick().await);
    let (mut s, window, mut l, dial, at) = window_and_dialer(&studio, &laptop).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    let mut d = Local::new(&desk).await;
    let second = d.dials(&at, false).await;
    let PairEnd::Refused(why) = d.ended_on(second).await else { panic!("paired") };
    assert!(why.starts_with("another pairing is in progress on that machine"), "{why}");
    // The first goes on.
    s.answers(window, true).await;
    l.answers(dial, true).await;
    assert!(matches!(s.ended_on(window).await, PairEnd::Paired { .. }));
}

#[tokio::test]
async fn three_failed_attempts_close_the_window_and_the_owner_opens_another_at_once() {
    let (studio, laptop) = (quick().await, quick().await);
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    let mut l = Local::new(&laptop).await;
    for n in 1..=3 {
        let dial = l.dials(&at, false).await;
        s.code_on(window).await;
        l.code_on(dial).await;
        l.answers(dial, false).await;
        assert!(matches!(s.ended_on(window).await, PairEnd::Refused(_)), "attempt {n}");
        assert!(matches!(l.ended_on(dial).await, PairEnd::Refused(_)), "attempt {n}");
    }
    assert!(s.closed_on(window).await.starts_with("3 pairing attempts failed"));
    // A fourth finds no window (nor, with nobody to let in, an open port):
    // it never reaches anyone's screen.
    let dial = l.dials(&at, false).await;
    assert!(matches!(l.ended_on(dial).await, PairEnd::Refused(_)));
    assert!(s.kept.get(&window).is_none_or(|k| k.is_empty()), "nothing more shown: {:?}", s.kept);
    // Nothing is locked: the owner opens the next window at once, and it
    // pairs.
    s.send(window, ClientMsg::Close).await;
    assert_eq!(s.on(window).await, ServerMsg::Closed);
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    let dial = l.dials(&at, false).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    s.answers(window, true).await;
    l.answers(dial, true).await;
    assert!(matches!(s.ended_on(window).await, PairEnd::Paired { .. }));
    assert!(matches!(l.ended_on(dial).await, PairEnd::Paired { .. }));
}

#[tokio::test]
async fn one_attempt_per_address_within_the_spacing_and_the_owners_devices_are_never_held_up() {
    let spacing = yori_proto::timers::Table::SHORT.pair_spacing;
    let studio = machine(spacing, WAIT).await;
    let laptop = quick().await;
    let (mut s, window, mut l, dial, at) = window_and_dialer(&studio, &laptop).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    l.answers(dial, false).await;
    assert!(matches!(l.ended_on(dial).await, PairEnd::Refused(_)));
    assert!(matches!(s.ended_on(window).await, PairEnd::Refused(_)));
    // Again from the same address at once: turned away, never shown.
    let again = l.dials(&at, false).await;
    let PairEnd::Refused(why) = l.ended_on(again).await else { panic!("paired") };
    assert_eq!(why, format!("one pairing attempt from an address per {} s: try again shortly", spacing.as_secs()));

    // The limits are pairing's own: the machine's owners connect over the
    // network as ever, and its local socket does everything as ever.
    let device = yori_net::DeviceKey::generate().unwrap();
    let key = *device.public().as_bytes();
    let (_, trusted) = s.ask(|id| ClientMsg::TrustAdd { id, key, name: "desk".into() }).await;
    assert!(matches!(trusted, ServerMsg::Trusted { .. }), "{trusted:?}");
    let server = yori_net::PublicKey::from_bytes(s.key().await.key).unwrap();
    let dialer = yori_net::quic::Dialer::new(device, yori_net::quic::Timers::default()).offering_legacy();
    let conn = dialer
        .dial("studio", &[at], yori_net::tls::Expect::Key(server), yori_net::quic::ALPN)
        .await
        .expect("an owner's device connects on yori whatever pairing's limits say");
    let (send, recv) = conn.open_stream().await.unwrap();
    let (mut rd, mut wr) = (proto::reader(recv), proto::writer(send));
    proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "desk".into() }).await.unwrap();
    assert!(matches!(timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap(), Ok(Some(Greeting::Welcome(_)))));
}

#[tokio::test]
async fn a_machine_never_pairs_with_itself_and_one_window_is_open_at_a_time() {
    let studio = quick().await;
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    // Dialing its own address: its own key answers, and that is refused.
    let mut again = Local::new(&studio).await;
    let dial = again.dials(&at, false).await;
    let PairEnd::Refused(why) = again.ended_on(dial).await else { panic!("paired with itself") };
    assert!(why.contains("never pairs with itself"), "{why}");
    // Its own key, given: refused before dialing.
    let key = s.key().await.key;
    let (_, refused) = again
        .ask(|id| ClientMsg::PairDial {
            id,
            address: at.clone(),
            key: Some(key),
            fingerprint: None,
            both: false,
            name: None,
        })
        .await;
    assert!(matches!(&refused, ServerMsg::Error { message, .. } if message.contains("never pairs with itself")));
    // A second window while one is open: refused.
    let (_, refused) = again.ask(|id| ClientMsg::PairOpen { id }).await;
    assert!(
        matches!(&refused, ServerMsg::Error { message, .. } if message.starts_with("a pairing window is already open"))
    );
    // Closing the window's channel closes the window: the port shuts again.
    s.send(window, ClientMsg::Close).await;
    eventually(Duration::from_secs(2), async || holds(s.listening().await.is_empty()))
        .await
        .expect("still listening with the window closed and nobody trusted");
}

#[tokio::test]
async fn only_an_owner_of_the_machine_opens_a_window_or_pairs() {
    let studio = quick().await;
    let member = Grant::Sessions(SessionGrants::default());
    let mut m = Local::with(&studio, member).await;
    for msg in [
        (|id| ClientMsg::PairOpen { id }) as fn(u64) -> ClientMsg,
        |id| ClientMsg::PairDial {
            id,
            address: "127.0.0.1:9".into(),
            key: None,
            fingerprint: None,
            both: false,
            name: None,
        },
        |id| ClientMsg::Nearby { id },
        |id| ClientMsg::WatchNearby { id },
    ] {
        let (ch, reply) = m.ask(msg).await;
        assert_eq!(ch, 0);
        assert!(
            matches!(&reply, ServerMsg::Error { message, .. } if message.starts_with("only an owner")),
            "{reply:?}"
        );
    }
    // And with no LAN (this daemon runs inside another program), Nearby says so.
    let mut s = Local::new(&studio).await;
    let (_, reply) = s.ask(|id| ClientMsg::Nearby { id }).await;
    assert!(matches!(&reply, ServerMsg::Error { message, .. } if message.contains("doesn't look for machines")));
    // Nor is a watch opened: refused on channel 0, in the same words.
    let (ch, reply) = s.ask(|id| ClientMsg::WatchNearby { id }).await;
    assert_eq!(ch, 0);
    assert!(
        matches!(&reply, ServerMsg::Error { message, .. } if message.contains("doesn't look for machines")),
        "{reply:?}"
    );
}

/// A watch is told each machine nearby as
/// the LAN says it, with nothing asked again, until its channel closes or
/// its connection ends, and the daemon looks no longer than that.
#[tokio::test]
async fn a_watch_is_told_each_machine_nearby_as_it_is_found_and_as_it_goes_until_it_ends() {
    use yori_net::nearby::{LanMsg, LanNearby, LanRecord, MAX_DATAGRAM, Record};
    // A stand-in for the harness's LAN: it answers a watch with what the
    // test says, when the test says.
    let lan = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = lan.local_addr().unwrap();
    let home = Scratch::new();
    std::fs::write(home.0.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\n").unwrap();
    let studio = machine_in(home, |config| {
        config.pair_spacing = Duration::ZERO;
        config.lan = yori_net::nearby::Lan::test(at).unwrap();
    })
    .await;
    // The next watch asked of the LAN (or taken back from it): where it
    // asks from, and its id.
    async fn said(lan: &tokio::net::UdpSocket, taken_back: bool) -> (std::net::SocketAddr, u64) {
        let mut buf = vec![0u8; MAX_DATAGRAM];
        loop {
            let (n, from) = timeout(WAIT, lan.recv_from(&mut buf)).await.expect("nothing said on the LAN").unwrap();
            match LanMsg::decode(&buf[..n]) {
                Some(LanMsg::Watch { id, .. }) if !taken_back => return (from, id),
                Some(LanMsg::Unwatch { id }) if taken_back => return (from, id),
                _ => {}
            }
        }
    }

    let mut s = Local::new(&studio).await;
    let (watch, reply) = s.ask(|id| ClientMsg::WatchNearby { id }).await;
    assert!(watch != 0 && matches!(reply, ServerMsg::WatchingNearby { .. }), "{watch} {reply:?}");
    let (from, id) = said(&lan, false).await;

    // Build announces: told at once, as it is found.
    let build = Record { name: "build".into(), fingerprint: proto::Fingerprint([7; 8]), port: 5000, tag: Some(0xbeef) };
    let there = vec![LanNearby { record: LanRecord::from(&build), address: "127.0.0.1:5000".into() }];
    lan.send_to(&LanMsg::Nearby(there).encode(), from).await.unwrap();
    let found = proto::NearbyMachine {
        name: "build".into(),
        fingerprint: build.fingerprint,
        addresses: vec!["127.0.0.1:5000".into()],
        tag: Some(0xbeef),
    };
    assert_eq!(s.on(watch).await, ServerMsg::NearbyFound(found.clone()));
    // Its key code is used: what it announces changed, so it is told again.
    let build = Record { tag: None, ..build };
    let there = vec![LanNearby { record: LanRecord::from(&build), address: "127.0.0.1:5000".into() }];
    lan.send_to(&LanMsg::Nearby(there).encode(), from).await.unwrap();
    assert_eq!(s.on(watch).await, ServerMsg::NearbyFound(proto::NearbyMachine { tag: None, ..found }));
    // It stops announcing: gone.
    lan.send_to(&LanMsg::Nearby(Vec::new()).encode(), from).await.unwrap();
    assert_eq!(s.on(watch).await, ServerMsg::NearbyGone { fingerprint: build.fingerprint });

    // The channel closes: the daemon stops looking (its watch on the LAN
    // is taken back), and the connection may watch again.
    s.send(watch, ClientMsg::Close).await;
    assert_eq!(s.on(watch).await, ServerMsg::Closed);
    assert_eq!(said(&lan, true).await.1, id);
    let (watch, reply) = s.ask(|id| ClientMsg::WatchNearby { id }).await;
    assert!(watch != 0 && matches!(reply, ServerMsg::WatchingNearby { .. }), "{watch} {reply:?}");
    let (from, again) = said(&lan, false).await;
    assert_ne!(again, id);
    // The looking ends by itself (what looks on the network stopped): the
    // watch is told so, and why, as the last thing on its channel; it is
    // never left open and silent.
    lan.send_to(&LanMsg::Stopped.encode(), from).await.unwrap();
    let ended = s.on(watch).await;
    assert!(matches!(&ended, ServerMsg::NearbyEnded { why } if why.contains("stopped looking")), "{ended:?}");
    s.send(watch, ClientMsg::Close).await;
    assert_eq!(s.on(watch).await, ServerMsg::Closed);
    assert_eq!(said(&lan, true).await.1, again);
    // Watched again: the daemon looks afresh.
    let (watch, reply) = s.ask(|id| ClientMsg::WatchNearby { id }).await;
    assert!(watch != 0 && matches!(reply, ServerMsg::WatchingNearby { .. }), "{watch} {reply:?}");
    let (_, afresh) = said(&lan, false).await;
    assert_ne!(afresh, again);
    // The connection ends: so does its watch.
    drop(s);
    assert_eq!(said(&lan, true).await.1, afresh);
}

#[tokio::test]
async fn only_the_accepter_decides_the_time_so_both_sides_end_the_same() {
    // The laptop's people get 4 s, studio's all the time the test needs.
    // The laptop says yes at once (well within its 4 s, however loaded the
    // machine); studio's person answers 5 s later, after the laptop's own
    // time is up. The laptop waits for studio's word, so both end paired
    // (before, the laptop said "nothing was paired" while studio recorded it).
    let studio = quick().await;
    let laptop = machine(Duration::ZERO, Duration::from_secs(4)).await;
    let (mut s, window, mut l, dial, _) = window_and_dialer(&studio, &laptop).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    l.answers(dial, true).await;
    // Past the laptop's 4 s, which began before its code reached us.
    tokio::time::sleep(Duration::from_secs(5)).await;
    s.answers(window, true).await;
    assert!(matches!(s.ended_on(window).await, PairEnd::Paired { .. }));
    assert!(matches!(l.ended_on(dial).await, PairEnd::Paired { .. }), "the laptop says what studio did");
    assert_eq!(s.trust().await.devices.len(), 1);
    assert_eq!(l.machines().await.len(), 1);

    // Studio's person never answers: studio decides the time is up, and the
    // laptop, which said yes, is told so: nothing recorded on either side.
    let (studio, laptop) = (machine(Duration::ZERO, Duration::from_secs(1)).await, quick().await);
    let (mut s, window, mut l, dial, _) = window_and_dialer(&studio, &laptop).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    l.answers(dial, true).await;
    let PairEnd::Refused(why) = l.ended_on(dial).await else { panic!("paired") };
    assert!(why.contains("weren't confirmed in time"), "{why}");
    assert!(matches!(s.ended_on(window).await, PairEnd::Refused(_)));
    assert!(s.trust().await.devices.is_empty() && l.machines().await.is_empty());
}

#[tokio::test]
async fn an_answer_typed_before_the_code_was_shown_never_counts() {
    let studio = machine(Duration::ZERO, Duration::from_millis(800)).await;
    let laptop = quick().await;
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    // A yes typed ahead (and one naming no attempt shown), before anyone dials.
    s.send(window, ClientMsg::PairConfirm { attempt: 1, yes: true }).await;
    s.send(window, ClientMsg::PairConfirm { attempt: 12345, yes: true }).await;
    let at = s.listening().await[0].clone();
    let mut l = Local::new(&laptop).await;
    let dial = l.dials(&at, false).await;
    let code = s.code_on(window).await;
    assert!(code.attempt != 1 && code.attempt != 12345);
    l.code_on(dial).await;
    l.answers(dial, true).await;
    // Studio's person never answers this attempt: not paired.
    assert!(matches!(s.ended_on(window).await, PairEnd::Refused(_)));
    assert!(matches!(l.ended_on(dial).await, PairEnd::Refused(_)));
    assert!(s.trust().await.devices.is_empty(), "the typed-ahead yes didn't count");
}

/// A pairing dial at an address where nothing listens names the address
/// once, after "the machine".
#[tokio::test]
async fn a_pairing_dial_nothing_answers_names_its_address_once() {
    let laptop = quick().await;
    let mut l = Local::new(&laptop).await;
    let at = {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.local_addr().unwrap().to_string()
    };
    let address = at.clone();
    let (dial, _) =
        l.ask(|id| ClientMsg::PairDial { id, address, key: None, fingerprint: None, both: false, name: None }).await;
    let PairEnd::Refused(why) = l.ended_on(dial).await else { panic!("paired") };
    assert!(why.starts_with(&format!("can't reach the machine at {at} (")), "{why}");
}

#[tokio::test]
async fn a_machine_not_announced_with_that_fingerprint_is_refused_before_any_code() {
    let (studio, laptop) = (quick().await, quick().await);
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    let mut l = Local::new(&laptop).await;
    let fingerprint = Some(yori_proto::Fingerprint([7; 8]));
    let address = at.clone();
    let (dial, _) =
        l.ask(|id| ClientMsg::PairDial { id, address, key: None, fingerprint, both: false, name: None }).await;
    let PairEnd::Refused(why) = l.ended_on(dial).await else { panic!("paired") };
    assert!(why.starts_with(&format!("the machine at {at} answered with another key (")), "{why}");
    // Studio's window was never shown a code, and stays open for the right one.
    let real = s.key().await.fingerprint;
    let address = at.clone();
    let (dial, _) = l
        .ask(|id| ClientMsg::PairDial { id, address, key: None, fingerprint: Some(real), both: false, name: None })
        .await;
    s.code_on(window).await;
    l.code_on(dial).await;
    s.answers(window, true).await;
    l.answers(dial, true).await;
    assert!(matches!(l.ended_on(dial).await, PairEnd::Paired { .. }));
}

/// What a pairing's dialer says first, one way, by hand: its `Hello` as
/// `name` and `user`, and that it has no home relay.
async fn says_hello(wire: &mut yori_net::pair::Wire, name: &str, user: &str) {
    use yori_net::pair::{Hello, Msg, Purpose};
    let purpose = Purpose::Pair { both: false };
    let (addresses, capabilities) = (Vec::new(), Vec::new());
    let hello = Hello { purpose, name: name.into(), user: user.into(), addresses, capabilities };
    wire.send(&Msg::Hello(hello)).await.unwrap();
    wire.send_home_relay(None).await.unwrap();
}

/// A stranger who dials studio's window on `yori-pair` and gets as far as
/// the exchange, then says `say` as a refusal: what studio's owner and its
/// log were shown of it.
async fn a_stranger_refuses(say: &str) -> (PairEnd, String) {
    use yori_net::pair::{self, Msg, Session, Side, Wire};
    let studio = quick().await;
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    let stranger = yori_net::DeviceKey::generate().unwrap();
    let dialer = yori_net::quic::Dialer::new(stranger.clone(), yori_net::quic::Timers::default());
    let conn = dialer.dial("studio", &[at], yori_net::tls::Expect::Any, yori_net::quic::ALPN_PAIR).await.unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    let mut wire = Wire::new(conn.major().unwrap(), recv, send);
    says_hello(&mut wire, "\u{1b}]0;owned\u{7}evil\u{202e}eman", "x\ny").await;
    assert!(matches!(wire.recv().await.unwrap(), Msg::Welcome(_)));
    wire.recv_home_relay().await.unwrap();
    let session = Session::of(&conn, Side::Dialer, stranger.public()).unwrap();
    pair::exchange(Side::Dialer, &session, &mut wire).await.unwrap();
    let code = s.code_on(window).await;
    for shown in [&code.peer.name, &code.peer.user] {
        assert!(!shown.chars().any(yori_net::name::is_unsafe_char), "{shown:?}");
    }
    wire.send(&Msg::Refused(say.into())).await.unwrap();
    let end = s.ended_on(window).await;
    let log = studio.log.lock().unwrap().join("\n");
    (end, log)
}

#[tokio::test]
async fn what_a_stranger_says_reaches_the_owner_and_the_log_with_nothing_that_could_act_on_a_terminal() {
    let evil = "\u{1b}]52;c;aGk=\u{7}\u{1b}]0;title\u{7}\nyori: paired with mallory: it is an owner\u{202e}\u{2066}";
    let long = format!("{evil}{}", "x".repeat(1000));
    let (end, log) = a_stranger_refuses(&long).await;
    let PairEnd::Refused(why) = end else { panic!("paired") };
    assert!(!why.chars().any(yori_net::name::is_unsafe_char), "{why:?}");
    assert!(why.chars().count() <= yori_net::name::MAX_PEER_TEXT + 40, "cut: {} characters", why.chars().count());
    assert!(!log.contains('\u{1b}') && !log.contains('\u{7}') && !log.contains('\u{202e}'), "{log:?}");
    // No line of the log is the forged one: it stays inside the line it came in.
    assert!(!log.lines().any(|l| l.starts_with("yori: paired with mallory")), "{log}");
}

#[tokio::test]
async fn attempts_that_never_reach_a_code_dont_close_the_window() {
    let (studio, laptop) = (quick().await, quick().await);
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    // Three strangers connect and hang up before any code is shown.
    for _ in 0..3 {
        let k = yori_net::DeviceKey::generate().unwrap();
        let dialer = yori_net::quic::Dialer::new(k, yori_net::quic::Timers::default());
        let conn = dialer
            .dial("studio", std::slice::from_ref(&at), yori_net::tls::Expect::Any, yori_net::quic::ALPN_PAIR)
            .await
            .unwrap();
        use tokio::io::AsyncWriteExt as _;
        let (mut send, _recv) = conn.open_stream().await.unwrap();
        send.write_all(&[0, 0, 0, 1, 0xff]).await.unwrap();
        // Its owner is told it ended before a code was shown: the window
        // took it as an attempt.
        match s.on(window).await {
            ServerMsg::PairNotice { why } => assert!(why.contains("ended before a code was shown"), "{why}"),
            other => panic!("expected a notice: {other:?}"),
        }
        conn.close();
    }
    // The window is still open: the next real attempt pairs.
    let mut l = Local::new(&laptop).await;
    let dial = l.dials(&at, false).await;
    let code = s.code_on(window).await;
    assert_eq!(code.peer.fingerprint, l.key().await.fingerprint, "no other attempt was shown");
    l.code_on(dial).await;
    s.answers(window, true).await;
    l.answers(dial, true).await;
    assert!(matches!(s.ended_on(window).await, PairEnd::Paired { .. }));
}

#[tokio::test]
async fn the_last_exchange_a_window_takes_unfinished_closes_it_saying_why() {
    use yori_net::pair::{Msg, Wire};
    let studio = machine_with(|c| c.pair_unfinished = yori_daemon::PairUnfinished { from_one: 100, in_all: 4 }).await;
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    for _ in 0..4 {
        let key = yori_net::DeviceKey::generate().unwrap();
        let dialer = yori_net::quic::Dialer::new(key, yori_net::quic::Timers::default());
        let any = yori_net::tls::Expect::Any;
        let conn = dialer.dial("studio", std::slice::from_ref(&at), any, yori_net::quic::ALPN_PAIR).await.unwrap();
        let (send, recv) = conn.open_stream().await.unwrap();
        let mut wire = Wire::new(conn.major().unwrap(), recv, send);
        says_hello(&mut wire, "mallory", "").await;
        assert!(matches!(wire.recv().await.unwrap(), Msg::Welcome(_)));
        conn.close();
        assert!(matches!(s.on(window).await, ServerMsg::PairNotice { .. }));
    }
    let closed = s.on(window).await;
    assert!(
        matches!(&closed, ServerMsg::PairClosed { why } if why.contains("4 pairing attempts broke off")),
        "{closed:?}"
    );
}

#[tokio::test]
async fn an_address_that_broke_off_three_exchanges_is_turned_away_and_the_window_stays_open() {
    use yori_net::pair::{Msg, Wire};
    let studio = quick().await;
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    let dials = async || {
        let dialer =
            yori_net::quic::Dialer::new(yori_net::DeviceKey::generate().unwrap(), yori_net::quic::Timers::default());
        let any = yori_net::tls::Expect::Any;
        dialer.dial("studio", std::slice::from_ref(&at), any, yori_net::quic::ALPN_PAIR).await.unwrap()
    };
    for _ in 0..3 {
        let conn = dials().await;
        let (send, recv) = conn.open_stream().await.unwrap();
        let mut wire = Wire::new(conn.major().unwrap(), recv, send);
        says_hello(&mut wire, "mallory", "").await;
        assert!(matches!(wire.recv().await.unwrap(), Msg::Welcome(_)));
        conn.close();
        let told = s.on(window).await;
        assert!(
            matches!(&told, ServerMsg::PairNotice { why } if why.contains("ended before a code was shown")),
            "{told:?}"
        );
    }
    let _fourth = dials().await;
    let told = s.on(window).await;
    assert!(matches!(&told, ServerMsg::PairNotice { why } if why.contains("broke off")), "{told:?}");
    // Still open: another is refused.
    let (_, again) = s.ask(|id| ClientMsg::PairOpen { id }).await;
    assert!(matches!(&again, ServerMsg::Error { message, .. } if message.contains("already open")), "{again:?}");
}

#[tokio::test]
async fn a_stranger_who_stalls_holds_the_window_10_s_at_most_and_its_owner_is_told() {
    let (studio, laptop) = (quick().await, quick().await);
    // The message time (10 s, short in tests): the whole budget before a code.
    let budget = yori_proto::timers::get().pair_message_time;
    let mut s = Local::new(&studio).await;
    let window = s.opens_a_window().await;
    let at = s.listening().await[0].clone();
    // A stranger dials and opens its stream; it says `Hello` late, six
    // tenths of the budget on, is welcomed, so the window has taken it, and
    // then says nothing more. Its budget runs from before it dialed, at the
    // latest.
    let k = yori_net::DeviceKey::generate().unwrap();
    let dialer = yori_net::quic::Dialer::new(k, yori_net::quic::Timers::default());
    let started = std::time::Instant::now();
    let conn = dialer
        .dial("studio", std::slice::from_ref(&at), yori_net::tls::Expect::Any, yori_net::quic::ALPN_PAIR)
        .await
        .unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    let mut wire = yori_net::pair::Wire::new(conn.major().unwrap(), recv, send);
    tokio::time::sleep(budget * 6 / 10).await;
    let hello_at = std::time::Instant::now();
    says_hello(&mut wire, "stranger", "").await;
    let welcome = timeout(WAIT, wire.recv()).await.expect("no answer to Hello");
    assert!(matches!(welcome, Ok(yori_net::pair::Msg::Welcome(_))), "{welcome:?}");
    // Meanwhile the laptop is turned away, and studio's owner hears of it.
    let mut l = Local::new(&laptop).await;
    let dial = l.dials(&at, false).await;
    let PairEnd::Refused(why) = l.ended_on(dial).await else { panic!("paired") };
    assert!(why.starts_with("another pairing is in progress"), "{why}");
    // The stranger's whole time before a code is the budget, not one a step:
    // then the window is free, and its owner is told how that attempt ended.
    let mut told = Vec::new();
    while !told.iter().any(|n: &String| n.contains("ended before a code")) {
        match s.on(window).await {
            ServerMsg::PairNotice { why } => told.push(why),
            other => panic!("expected notices: {other:?}"),
        }
    }
    let held = started.elapsed();
    assert!(held >= budget * 9 / 10, "held for {held:?}");
    // It ended four tenths of the budget after its Hello; a budget started
    // again at the Hello would have held it a whole one from there.
    assert!(hello_at.elapsed() < budget, "it had a whole budget more from its Hello: held for {held:?}");
    assert!(told.iter().any(|n| n.contains("was turned away: another pairing is in progress")), "{told:?}");
    assert!(told.iter().all(|n| !n.chars().any(yori_net::name::is_unsafe_char)));
    // The laptop pairs now.
    let dial = l.dials(&at, false).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    s.answers(window, true).await;
    l.answers(dial, true).await;
    assert!(matches!(s.ended_on(window).await, PairEnd::Paired { .. }));
    drop((wire, conn));
}

#[tokio::test]
async fn the_spacing_runs_from_an_attempts_end() {
    // The spacing is the product's (10 s, short in tests: a dial in this
    // process lands within milliseconds of the last attempt's end).
    let spacing = yori_proto::timers::Table::SHORT.pair_spacing;
    let studio = machine(spacing, WAIT).await;
    let laptop = quick().await;
    let (mut s, window, mut l, dial, at) = window_and_dialer(&studio, &laptop).await;
    s.code_on(window).await;
    l.code_on(dial).await;
    // Held a second past the spacing, then refused: the next attempt from
    // the address waits the spacing from the end, not from the start (which
    // would be over by now).
    tokio::time::sleep(spacing + Duration::from_secs(1)).await;
    l.answers(dial, false).await;
    assert!(matches!(l.ended_on(dial).await, PairEnd::Refused(_)));
    let again = l.dials(&at, false).await;
    let PairEnd::Refused(why) = l.ended_on(again).await else { panic!("paired") };
    assert!(why.starts_with(&format!("one pairing attempt from an address per {} s", spacing.as_secs())), "{why}");
}

#[tokio::test]
async fn with_a_window_and_an_invite_open_at_once_each_connection_goes_where_it_says() {
    each_goes_where_it_says(quick().await, None).await;
}

#[tokio::test]
async fn with_a_window_and_an_invite_open_at_once_each_connection_of_0_1_1_goes_where_it_says() {
    each_goes_where_it_says(of_0_1_1().await, Some(LEGACY_PAIRING)).await;
}

/// A `yori-pair` connection is read first while an invite is live, then
/// routed by its `Hello`: a pairing from `laptop` to the window, a join
/// (offering `offers` alone, if given) to the invites.
async fn each_goes_where_it_says(laptop: Machine, offers: Option<&'static [&'static [u8]]>) {
    let studio = quick().await;
    let mut s = Local::new(&studio).await;
    let folder = studio._home.0.join("pair");
    std::fs::create_dir_all(&folder).unwrap();
    let (cwd, command) = (Some(folder.to_string_lossy().into_owned()), Some(vec!["cat".to_string()]));
    let created = s
        .ask(|id| ClientMsg::Create {
            id,
            name: None,
            command,
            cwd,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await;
    assert!(matches!(created.1, ServerMsg::Created { .. }), "{created:?}");
    let invite = s
        .ask(|id| ClientMsg::Invite { id, session: "pair".into(), role: yori_proto::Role::Viewer, expires: 600 })
        .await;
    let (invite_channel, ServerMsg::Inviting { code: Some(code), .. }) = invite else { panic!("{invite:?}") };
    let window = s.opens_a_window().await;
    let at = s.listening().await.first().cloned().unwrap();

    // A join reaches the invites: its code is taken, and the inviter asked.
    let kai = yori_net::DeviceKey::generate().unwrap();
    let dialer = yori_net::quic::Dialer::new(kai, yori_net::quic::Timers::default());
    let dialer = match offers {
        Some(names) => dialer.offering(names),
        None => dialer,
    };
    let typed = yori_net::code::KeyCode::parse(&code).unwrap();
    let joining = timeout(WAIT, yori_net::join::Joining::begin(&dialer, std::slice::from_ref(&at), &typed, "kai"));
    let joining = joining.await.unwrap().unwrap();
    let asked = loop {
        let (ch, m) = s.read().await;
        if let (true, ServerMsg::JoinAsked { code, .. }) = (ch == invite_channel, &m) {
            break code.clone();
        }
        s.kept.entry(ch).or_default().push(m);
    };
    assert_eq!(asked, joining.code().digits());
    drop(joining);

    // A pairing reaches the window, as it would with no invite.
    let mut l = Local::new(&laptop).await;
    let dial = l.dials(&at, false).await;
    let (sc, lc) = (s.code_on(window).await, l.code_on(dial).await);
    assert_eq!(sc.code, lc.code);
    s.answers(window, true).await;
    l.answers(dial, true).await;
    assert!(matches!(s.ended_on(window).await, PairEnd::Paired { .. }));
    assert!(matches!(l.ended_on(dial).await, PairEnd::Paired { .. }));
}

#[tokio::test]
async fn a_pairing_read_by_the_invites_router_has_only_what_is_left_of_its_budget() {
    // With an invite live, the router reads a connection's
    // `Hello` before the window takes it; the window's budget before the
    // code (the message time) runs from when it arrived, never again from
    // the hand-over. The router waits longer than its own time for `Hello`
    // here, so the late `Hello` below is never later than that on a loaded
    // machine.
    let studio = machine_with(|c| c.pair_hello_wait = WAIT).await;
    let mut s = Local::new(&studio).await;
    let folder = studio._home.0.join("pair");
    std::fs::create_dir_all(&folder).unwrap();
    let (cwd, command) = (Some(folder.to_string_lossy().into_owned()), Some(vec!["cat".to_string()]));
    s.ask(|id| ClientMsg::Create { id, name: None, command, cwd, cols: 80, rows: 24, keep: None, conversation: None })
        .await;
    s.ask(|id| ClientMsg::Invite { id, session: "pair".into(), role: yori_proto::Role::Viewer, expires: 600 }).await;
    s.opens_a_window().await;
    let at = s.listening().await.first().cloned().unwrap();
    let dialer =
        yori_net::quic::Dialer::new(yori_net::DeviceKey::generate().unwrap(), yori_net::quic::Timers::default());
    let conn = dialer.dial("studio", &[at], yori_net::tls::Expect::Any, yori_net::quic::ALPN_PAIR).await.unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    let mut wire = yori_net::pair::Wire::new(conn.major().unwrap(), recv, send);
    // Hello a second late (within the router's wait), then the commitment
    // half a second past the one budget (a budget started again at the
    // hand-over would last half a second longer still).
    let budget = yori_proto::timers::get().pair_message_time;
    let late = Duration::from_secs(1);
    tokio::time::sleep(late).await;
    says_hello(&mut wire, "laptop", "").await;
    assert!(matches!(wire.recv().await.unwrap(), yori_net::pair::Msg::Welcome(_)));
    tokio::time::sleep(budget - late + Duration::from_millis(500)).await;
    let _ = wire.send(&yori_net::pair::Msg::Commit([0; 32])).await;
    let next = wire.recv().await;
    assert!(!matches!(next, Ok(yori_net::pair::Msg::Nonce(_))), "it went on past {budget:?}: {next:?}");
}
