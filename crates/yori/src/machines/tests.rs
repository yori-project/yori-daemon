//! Picking a machine, what a check says, and dialing one.

use super::dial::{refused_before, telling};
use super::list::{Check, check, path_json, ssh_words, state};
use super::*;
use yori_net::quic::{ALPN, Dialer, Ended, Via};
use yori_net::tls::Expect;
use yori_proto::Fingerprint;

fn machine(name: &str, fp: [u8; 8], key: [u8; 32]) -> MachineInfo {
    MachineInfo {
        name: name.into(),
        fingerprint: Fingerprint(fp),
        key,
        addresses: vec!["127.0.0.1:4710".into()],
        gives: Gives::Owner,
        since: 0,
        refused: None,
        ssh: None,
        seen_ago: None,
        relay: None,
        let_in: vec![],
    }
}

#[test]
fn a_machine_that_refused_this_home_is_never_said_to_be_offline() {
    let why = "this machine no longer trusts your key 4f2c…a91e";
    let now = state(&Check::Refused { why: why.into(), told: false }, Some(60));
    assert_eq!(now, format!("doesn't trust this machine: it said {why:?}"));
    let told = state(&Check::Refused { why: why.into(), told: true }, None);
    assert!(told.starts_with("doesn't trust this machine") && told.ends_with("when it was last reached"), "{told}");
    assert_eq!(state(&Check::Offline("no answer within 3 s".into()), None), "offline: no answer within 3 s");
    assert_eq!(state(&Check::Not, None), "not checked");
    let mut m = machine("kai-box", [1; 8], [2; 32]);
    m.gives = Gives::Sessions(vec![]);
    assert_eq!(refused_before(&m, why), format!("kai-box refused this machine when it was last reached: {why}"));
}

#[test]
fn a_machine_not_reached_now_says_when_it_last_was_as_this_home_keeps_it() {
    // The daemon's age, in the app's
    // words; a machine never reached, or a daemon that doesn't keep
    // it, says what it said before.
    let offline = |seen| state(&Check::Offline("no answer within 3 s".into()), seen);
    assert_eq!(offline(Some(2 * 86_400)), "offline · seen 2 days ago: no answer within 3 s");
    assert_eq!(offline(Some(200)), "offline · seen 3 min ago: no answer within 3 s");
    assert_eq!(offline(Some(5)), "offline · seen just now: no answer within 3 s");
    assert_eq!(offline(None), "offline: no answer within 3 s");
    assert_eq!(state(&Check::Not, Some(3 * 3600)), "not checked · seen 3 h ago");
    // Online now: the round trip, never an age.
    assert_eq!(state(&Check::Online(400, Via::Direct, None), Some(9)), "online (direct, 0.4 ms)");
    assert_eq!(state(&Check::Online(140_000, Via::Relayed, None), None), "online (through its relay, 140 ms)");
    assert_eq!((path_json(Via::Direct), path_json(Via::Relayed)), ("direct", "relayed"));
}

#[tokio::test]
async fn a_check_that_gets_no_answer_says_what_the_machine_said_when_it_was_last_reached() {
    // An address nothing listens on: no answer. Kept: it refused.
    let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut m = machine("kai-box", [1; 8], *yori_net::DeviceKey::generate().unwrap().public().as_bytes());
    m.addresses = vec![quiet.local_addr().unwrap().to_string()];
    const WAIT: Duration = Duration::from_millis(300);
    let dialer = Dialer::new(yori_net::DeviceKey::generate().unwrap(), Timers::default()).patience(WAIT);
    assert!(matches!(check(dialer.clone(), m.clone(), WAIT).await, Check::Offline(_)));
    m.refused = Some(yori_proto::MachineRefused { why: "no".into(), since: 1 });
    assert_eq!(check(dialer, m, WAIT).await, Check::Refused { why: "no".into(), told: true });
}

#[test]
fn getting_in_is_told_with_its_kind_to_a_daemon_that_reads_it_and_as_before_to_an_older_one() {
    // Only a reach that got in forgets
    // a refusal, so this home's daemon is told that is what it is.
    let rd: crate::Rd = Box::new(tokio::io::empty());
    let wr: crate::Wr = Box::new(tokio::io::sink());
    let mut here = Conn {
        rd: yori_proto::reader(rd),
        wr: yori_proto::writer(wr),
        id: 1,
        next: 0,
        link: None,
        telling: None,
        on: None,
        capabilities: yori_proto::CAPABILITIES.iter().map(|c| c.to_string()).collect(),
        speech: crate::Speech::Legacy { version: yori_proto::PROTOCOL_VERSION },
    };
    let kind = yori_proto::ReachKind::GotIn;
    assert_eq!(telling(&here, [7; 32], None)(1), ClientMsg::ReachedMachine { id: 1, key: [7; 32], kind });
    let no = Some("no".to_string());
    assert_eq!(telling(&here, [7; 32], no.clone())(2), ClientMsg::MachineReached { id: 2, key: [7; 32], refused: no });
    here.capabilities.retain(|c| c != "reach-kind");
    assert_eq!(telling(&here, [7; 32], None)(3), ClientMsg::MachineReached { id: 3, key: [7; 32], refused: None });
}

#[test]
fn a_machines_ssh_address_is_said_with_its_port_only_when_it_has_one() {
    assert_eq!(ssh_words(None), "no ssh address");
    let at = yori_proto::SshAddress { address: "alice@build".into(), port: None };
    assert_eq!(ssh_words(Some(&at)), "ssh alice@build");
    let at = yori_proto::SshAddress { address: "alice@build".into(), port: Some(2222) };
    assert_eq!(ssh_words(Some(&at)), "ssh alice@build, port 2222");
}

#[test]
fn a_machine_is_named_by_name_key_or_fingerprint_prefix_and_never_guessed() {
    let real = yori_net::DeviceKey::generate().unwrap().public();
    let all = vec![
        machine("studio", [0x4f, 0x2c, 0x91, 0xd0, 1, 2, 3, 4], *real.as_bytes()),
        machine("desk", [0x4f, 0x2c, 0x91, 0xd0, 9, 9, 9, 9], [1; 32]),
    ];
    assert_eq!(pick(&all, "studio").unwrap().name, "studio");
    assert_eq!(pick(&all, &real.to_string()).unwrap().name, "studio");
    assert_eq!(pick(&all, "4f2c 91d0 0102").unwrap().name, "studio");
    let e = pick(&all, "4f2c91d0").unwrap_err().to_string();
    assert!(e.contains("more than one fingerprint"), "{e}");
    let e = pick(&all, "stu").unwrap_err().to_string();
    assert_eq!(e, "no machine is called \"stu\" (the machines this home dials: studio, desk)");
    let e = pick(&[], "studio").unwrap_err().to_string();
    assert!(e.contains("dials no machines yet"), "{e}");
}

#[tokio::test]
async fn a_connection_to_another_machine_let_go_of_is_closed_and_its_end_told_before_anything_after() {
    // S-035's cli kind: `yori join` let go of its first connection to
    // studio, which stayed open (the task telling this home of it kept
    // it alive) until studio or the exit closed it, and its end, told
    // as reached, undid the refusal its attach was told meanwhile.
    use std::sync::{Arc, Mutex};
    use yori_proto::{Greeting, ReachKind, Welcome};
    const WAIT: Duration = Duration::from_secs(10);
    let mut template = *b"/tmp/yori-mc-XXXXXX\0";
    // SAFETY: a writable NUL-terminated template that outlives the call.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
    let home = std::path::PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
    // This home's stand-in daemon: what each `MachineReached` said, in order.
    let socket = tokio::net::UnixListener::bind(home.join("daemon.sock")).unwrap();
    let told: Arc<Mutex<Vec<ClientMsg>>> = Arc::default();
    let noted = told.clone();
    let serving = tokio::spawn(async move {
        loop {
            let (stream, _) = socket.accept().await.unwrap();
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (yori_proto::reader(r), yori_proto::writer(w));
            yori_proto::recv_hello(&mut rd).await.unwrap().unwrap();
            let capabilities = yori_proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
            let welcome = Welcome { client_id: 1, role: yori_proto::Role::Owner, capabilities };
            yori_proto::send_greeting(&mut wr, &Greeting::Welcome(welcome)).await.unwrap();
            let (_, msg): (u16, ClientMsg) = yori_proto::recv_on(&mut rd).await.unwrap().unwrap();
            let id = msg.id().expect("a request");
            noted.lock().unwrap().push(msg);
            yori_proto::send_on(&mut wr, 0, &ServerMsg::Done { id }).await.unwrap();
        }
    });
    // Studio, and a connection to it as `dial` makes one.
    let studio = yori_net::DeviceKey::generate().unwrap();
    let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut listener = yori_net::quic::Listener::on(udp, &studio, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let dialer = Dialer::new(yori_net::DeviceKey::generate().unwrap(), Timers::default());
    let at = vec![listener.local_addr().to_string()];
    let mut connect = async || {
        let (dialed, arrived) = tokio::join!(dialer.dial("studio", &at, Expect::Key(studio.public()), ALPN), async {
            tokio::time::timeout(WAIT, listener.accept()).await.unwrap().unwrap()
        });
        let link = dialed.unwrap();
        let telling = tokio::spawn(yori_client::reach::keep_home_told(
            home.clone(),
            "kai".into(),
            *studio.public().as_bytes(),
            link.path(),
            yori_client::reach::REACHED_EVERY,
        ));
        let rd: crate::Rd = Box::new(tokio::io::empty());
        let wr: crate::Wr = Box::new(tokio::io::sink());
        let conn = Conn {
            rd: yori_proto::reader(rd),
            wr: yori_proto::writer(wr),
            id: 1,
            next: 0,
            link: Some(Box::new(link)),
            telling: Some(telling),
            on: Some("studio".into()),
            capabilities: vec![],
            speech: crate::Speech::Legacy { version: yori_proto::PROTOCOL_VERSION },
        };
        (conn, arrived)
    };

    // Closed: by the time that returns, its end is told, so whatever is
    // told next (another connection's refusal) comes after it.
    let (conn, arrived) = connect().await;
    conn.close().await;
    // As a connection that answered to its end, which never forgets a refusal.
    let ended = ClientMsg::ReachedMachine { id: 1, key: *studio.public().as_bytes(), kind: ReachKind::Ended };
    assert_eq!(*told.lock().unwrap(), vec![ended], "its end, told as that");
    let ended = tokio::time::timeout(WAIT, arrived.closed()).await.expect("studio sees it closed");
    assert_eq!(ended, Ended::Closed);

    // Dropped: closed there and then too, never left open to the exit.
    let (conn, arrived) = connect().await;
    drop(conn);
    let ended = tokio::time::timeout(WAIT, arrived.closed()).await.expect("studio sees it closed at once");
    assert_eq!(ended, Ended::Closed);
    serving.abort();
    let _ = std::fs::remove_dir_all(&home);
}
