//! End-to-end tests for the daemonless home (`Client::connect_home`, Gate M9e):
//! lock exclusion on `daemon.lock`, outgoing pairing to a real Linux daemon,
//! machine management, remote terminal attachment over QUIC, and local loopback
//! TCP forwards — with zero local daemon process on the client side.

use crate::support::{Machine, within};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use yori_client::{Client, Error, Event, Options, PairWith, PairingEvent, Size, SshAddress, StartTerminal};

/// A fresh scratch folder for a daemonless home, cleaned up on drop.
struct ScratchHome(std::path::PathBuf);

impl ScratchHome {
    fn new() -> ScratchHome {
        let mut template = *b"/tmp/yori-dl-XXXXXX\0";
        // SAFETY: NUL-terminated writable buffer alive for the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let dir = std::path::PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        ScratchHome(dir)
    }
}

impl Drop for ScratchHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn daemonless_home_locks_exclusively_and_refuses_local_daemon_calls() {
    let dir = ScratchHome::new();
    let home =
        within("open daemonless home", Client::connect_home(Options::new(&dir.0))).await.expect("open daemonless home");
    assert!(home.is_daemonless());
    assert!(dir.0.join("device.key").is_file(), "device.key created");
    assert!(dir.0.join("daemon.lock").is_file(), "daemon.lock created");
    assert!(!dir.0.join("daemon.sock").exists(), "no local daemon socket");

    let key = home.device_key().await.expect("device key");
    assert_eq!(key.len(), 52);

    // A second daemonless home against the same folder must be refused while locked.
    let second = Client::connect_home(Options::new(&dir.0)).await;
    assert!(matches!(second, Err(Error::NoDaemon(ref why)) if why.contains("held by another")));

    // Local-only calls return Error::NoLocalDaemon.
    assert!(matches!(home.open_pairing().await, Err(Error::NoLocalDaemon)));
    let started = home
        .start(StartTerminal {
            session: None,
            folder: None,
            command: None,
            size: Size { cols: 80, rows: 24 },
            keep: None,
            conversation: None,
        })
        .await;
    assert!(matches!(started, Err(Error::NoLocalDaemon)));

    drop(home);
    // Once dropped, opening the same home again succeeds and keeps the same key.
    let reopened =
        within("reopen daemonless home", Client::connect_home(Options::new(&dir.0))).await.expect("reopen after drop");
    assert_eq!(reopened.device_key().await.unwrap(), key);
}

#[tokio::test]
async fn daemonless_home_pairs_attaches_and_forwards_to_a_linux_server() {
    let server = Machine::new();
    let server_local = server.connect("server-owner").await;

    let win_dir = ScratchHome::new();
    let home = within("open daemonless home", Client::connect_home(Options::new(&win_dir.0)))
        .await
        .expect("open daemonless home");

    // 1. Pair outgoing from daemonless home to the Linux server's pairing window.
    let mut window =
        within("open server pairing window", server_local.open_pairing()).await.expect("open pairing window on server");
    let net: serde_json::Value = serde_json::from_str(&server.yori(&["net", "--json"])).unwrap();
    let addr = net["listening"][0].as_str().expect("server listens with a window open").to_string();
    let mut dial = within("dial pairing", home.pair(&addr, PairWith::default())).await.expect("start outgoing pairing");

    let (server_code, client_code) = tokio::join!(
        within("server code", async {
            loop {
                if let Some(PairingEvent::Code { code, .. }) = window.next().await {
                    return code;
                }
            }
        }),
        within("client code", async {
            loop {
                if let Some(PairingEvent::Code { code, .. }) = dial.next().await {
                    return code;
                }
            }
        }),
    );
    assert_eq!(server_code, client_code, "both sides see the same 6-digit SAS code");
    window.confirm(true).expect("server confirms");
    dial.confirm(true).expect("client confirms");

    let paired_name = within("client paired", async {
        loop {
            match dial.next().await {
                Some(PairingEvent::Paired { name, .. }) => return name,
                Some(PairingEvent::Refused(why)) => panic!("pairing refused: {why}"),
                Some(_) => {}
                None => panic!("pairing ended without Paired"),
            }
        }
    })
    .await;

    // 2. Machine management on the daemonless home.
    let machines = home.machines().await.expect("list machines");
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].name, paired_name);

    home.name_machine(&paired_name, "linux-box").await.expect("rename");
    home.set_ssh("linux-box", Some(SshAddress { address: "linux-box.example".into(), port: Some(22) }))
        .await
        .expect("set ssh");
    let machines = home.machines().await.expect("list after edit");
    assert_eq!(machines[0].name, "linux-box");
    assert_eq!(machines[0].ssh.as_ref().map(|s| s.address.as_str()), Some("linux-box.example"));

    // 3. Dial the Linux server over QUIC via remote_options (zero local daemon socket!)
    //    and attach to a real terminal running on the Linux server.
    let remote_opts = home.remote_options(Options::new(&win_dir.0));
    let remote = within("connect to linux-box", Client::connect_to_with(remote_opts, "linux-box"))
        .await
        .expect("connect over QUIC from daemonless home");

    let started = within(
        "start remote terminal",
        remote.start(StartTerminal {
            session: None,
            folder: None,
            command: Some(vec!["sh".into(), "-c".into(), "echo hello-from-linux; sleep 10".into()]),
            size: Size { cols: 80, rows: 24 },
            keep: Some(false),
            conversation: None,
        }),
    )
    .await
    .expect("start terminal on linux server");

    let mut attached = within("attach remote terminal", remote.attach(&started.terminal, Size { cols: 80, rows: 24 }))
        .await
        .expect("attach");
    let mut output = Vec::new();
    within("read terminal output", async {
        while !String::from_utf8_lossy(&output).contains("hello-from-linux") {
            match attached.next().await {
                Some(Event::Output(bytes)) | Some(Event::Redraw(bytes)) => {
                    attached.fed(bytes.len());
                    output.extend_from_slice(&bytes);
                }
                Some(_) => {}
                None => panic!("attachment ended before output arrived"),
            }
        }
    })
    .await;

    // 4. Open a local loopback TCP forward from the daemonless home to a TCP server
    //    listening on the Linux server's loopback, exchange bytes, and stop it.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind tcp test server");
    let remote_port = listener.local_addr().unwrap().port();
    let echo = tokio::spawn(async move {
        if let Ok((mut s, _)) = listener.accept().await {
            let _ = s.write_all(b"yori-forward-ok").await;
            let _ = s.shutdown().await;
        }
    });

    let forwarded = within("open forward", home.forward("linux-box", remote_port, None))
        .await
        .expect("open forward from daemonless home");
    assert_eq!(forwarded.forward.port, remote_port);

    let mut tcp = within("connect forwarded port", TcpStream::connect(("127.0.0.1", forwarded.forward.local)))
        .await
        .expect("connect local forwarded port");
    let mut buf = Vec::new();
    within("read forwarded bytes", tcp.read_to_end(&mut buf)).await.expect("read");
    assert_eq!(buf, b"yori-forward-ok");
    let _ = echo.await;

    home.stop_forward("linux-box", remote_port).await.expect("stop forward");
    assert!(home.forwards().await.unwrap().is_empty());

    // 5. Forget the machine cleanly.
    remote.close().await;
    home.forget("linux-box").await.expect("forget");
    assert!(home.machines().await.unwrap().is_empty());
}
