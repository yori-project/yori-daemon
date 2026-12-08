//! Noticing a new release: the daemon runs its own
//! `yori update --check` (here a stand-in script in a scratch folder) at
//! start and then every `release_check`, one at a time, and tells every
//! Owner of the machine the version it prints, at hello and as it changes.
//! Nobody else is told, nor a client from before version 33; a check that
//! fails changes nothing and is logged once; `check_for_updates = false`
//! and a daemon with no `yori` of its own never check.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Config, Daemon, Grant, Launch, Log, version};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, RELEASE_SINCE, ServerMsg};

use crate::support::eventually;

const WAIT: Duration = Duration::from_secs(30);

/// A stand-in for `yori`, in a scratch folder removed on drop: its
/// `update --check` prints what the folder's `latest` holds, or fails
/// when there is none; it counts its runs in `checks`, and says in
/// `overlaps` if it ever ran while another did.
struct Yori(PathBuf);

const CHECK: &str = r#"#!/bin/sh
d=$(dirname "$0")
[ "$*" = "update --check" ] || exit 9
mkdir "$d/checking" 2>/dev/null || echo overlap >> "$d/overlaps"
echo check >> "$d/checks"
if [ -f "$d/latest" ]; then
    cat "$d/latest"
    code=0
else
    echo "yori: couldn't fetch the latest release from the stand-in" >&2
    code=1
fi
rmdir "$d/checking"
exit $code
"#;

impl Yori {
    fn new() -> Yori {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let yori = Yori(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()));
        std::fs::write(yori.bin(), CHECK).unwrap();
        std::fs::set_permissions(yori.bin(), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::create_dir(yori.home()).unwrap();
        yori
    }

    fn bin(&self) -> PathBuf {
        self.0.join("yori")
    }

    fn home(&self) -> PathBuf {
        self.0.join("home")
    }

    /// The latest release is `version` from now (in one rename), or with
    /// `None` there is none to fetch.
    fn publish(&self, version: Option<&str>) {
        match version {
            Some(version) => {
                std::fs::write(self.0.join("latest.new"), format!("{version}\n")).unwrap();
                std::fs::rename(self.0.join("latest.new"), self.0.join("latest")).unwrap();
            }
            None => std::fs::remove_file(self.0.join("latest")).unwrap(),
        }
    }

    fn checks(&self) -> usize {
        std::fs::read_to_string(self.0.join("checks")).unwrap_or_default().lines().count()
    }

    /// Two more checks have begun: the first of them, begun after now,
    /// has ended and the daemon has taken what it found.
    async fn checked_again(&self) {
        let before = self.checks();
        let again = eventually(WAIT, async || if self.checks() >= before + 2 { Ok(()) } else { Err(self.checks()) });
        again.await.unwrap_or_else(|now| panic!("only {} more checks", now - before));
    }
}

impl Drop for Yori {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A daemon in `yori`'s home whose own `yori` is the stand-in, and what
/// it logs.
async fn daemon(yori: &Yori, updater: Option<&Path>) -> (Arc<Daemon>, Arc<Mutex<Vec<String>>>) {
    let mut config = Config::new(Some(yori.home()), None, version::info("test"), Launch::InProcess);
    config.updater = updater.map(Path::to_path_buf);
    let logged = Arc::new(Mutex::new(Vec::new()));
    let into = logged.clone();
    config.log = Log::to(move |line| into.lock().unwrap().push(line.to_string()));
    (Daemon::start(config).await.unwrap(), logged)
}

/// How many times the log says a check failed.
fn failures(logged: &Mutex<Vec<String>>) -> usize {
    logged.lock().unwrap().iter().filter(|l| l.contains("couldn't check for a new release")).count()
}

struct Conn {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
}

impl Conn {
    /// A connection welcomed with `grant`, having said hello in `version`.
    async fn connect(daemon: &Arc<Daemon>, grant: Grant, version: u32) -> Conn {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c = Conn { rd: proto::reader(r), wr: proto::writer(w) };
        proto::send_hello(&mut c.wr, &Hello { version, name: "t".into() }).await.unwrap();
        let greeting = proto::recv_greeting(&mut c.rd).await.unwrap();
        assert!(matches!(greeting, Some(Greeting::Welcome(_))), "{greeting:?}");
        c
    }

    /// The next latest release it tells, past its other news.
    async fn told(&mut self) -> Option<String> {
        loop {
            let next = timeout(WAIT, proto::recv_on(&mut self.rd)).await.expect("told nothing").unwrap();
            match next.expect("the daemon hung up") {
                (0, ServerMsg::Release { latest }) => return latest,
                (0, news) if news.is_owners_news() => {}
                other => panic!("expected the latest release, got {other:?}"),
            }
        }
    }

    /// Everything it is sent up to the answer to a request made now, but
    /// news other than a release's (its home relay, its direct paths).
    async fn sent_before_an_answer(&mut self) -> Vec<ServerMsg> {
        const ID: u64 = 7;
        proto::send_on(&mut self.wr, 0, &ClientMsg::LastUpdate { id: ID }).await.unwrap();
        let mut sent = Vec::new();
        loop {
            let next = timeout(WAIT, proto::recv_on(&mut self.rd)).await.expect("no answer").unwrap();
            let (_, msg): (u16, ServerMsg) = next.expect("the daemon hung up");
            if msg.id() == Some(ID) {
                return sent;
            }
            if matches!(msg, ServerMsg::Release { .. }) || !msg.is_owners_news() {
                sent.push(msg);
            }
        }
    }
}

#[tokio::test]
async fn release_told_to_owners_is_the_latest_signed_one_at_hello_and_as_it_changes() {
    let yori = Yori::new();
    let (d, logged) = daemon(&yori, Some(&yori.bin())).await;
    let _checks = d.check_for_releases().expect("it checks");

    // Nothing to fetch yet: an owner is told so at hello, before anything
    // it asks is answered; a member and a client of the version before
    // are told nothing.
    let mut owner = Conn::connect(&d, Grant::Machine, PROTOCOL_VERSION).await;
    assert_eq!(owner.told().await, None);
    let mut member = Conn::connect(&d, Grant::sessions([]), PROTOCOL_VERSION).await;
    let mut older = Conn::connect(&d, Grant::Machine, RELEASE_SINCE - 1).await;
    yori.checked_again().await;
    assert_eq!(failures(&logged), 1, "failing checks are logged once: {:?}", logged.lock().unwrap());

    // Published: told within a check, and to an owner who connects after.
    yori.publish(Some("0.4.18"));
    assert_eq!(owner.told().await.as_deref(), Some("0.4.18"));
    let mut later = Conn::connect(&d, Grant::Machine, PROTOCOL_VERSION).await;
    assert_eq!(later.told().await.as_deref(), Some("0.4.18"));

    // Checks that fail change nothing, and are logged once more; the same
    // release found again is told to nobody. The next thing an owner is
    // told is the next release.
    yori.checked_again().await;
    yori.publish(None);
    yori.checked_again().await;
    assert_eq!(failures(&logged), 2, "{:?}", logged.lock().unwrap());
    yori.publish(Some("0.4.19"));
    assert_eq!(owner.told().await.as_deref(), Some("0.4.19"));
    assert_eq!(later.told().await.as_deref(), Some("0.4.19"));

    // Through all of it, neither the member nor the older client was told.
    for (who, conn) in [("a member", &mut member), ("a client of the version before", &mut older)] {
        let sent = conn.sent_before_an_answer().await;
        assert!(sent.is_empty(), "{who} was sent {sent:?}");
    }
    assert!(!yori.0.join("overlaps").exists(), "two checks ran at once");
}

#[tokio::test]
async fn release_checks_are_never_made_when_the_setting_is_off_or_the_daemon_has_no_yori() {
    // `check_for_updates = false`: no check, said in the log, and an
    // owner is told no release is known.
    let off = Yori::new();
    std::fs::write(off.home().join("config.toml"), "check_for_updates = false\n").unwrap();
    off.publish(Some("0.4.18"));
    let (d, logged) = daemon(&off, Some(&off.bin())).await;
    assert!(d.check_for_releases().is_none());
    let said = logged.lock().unwrap().join("\n");
    assert!(said.contains("not checking for new releases: check_for_updates = false"), "{said}");
    let mut owner = Conn::connect(&d, Grant::Machine, PROTOCOL_VERSION).await;
    assert_eq!(owner.told().await, None);

    // No `yori` of its own (an in-process daemon): nothing to check with.
    let none = Yori::new();
    let (d, _) = daemon(&none, None).await;
    assert!(d.check_for_releases().is_none());
    let mut owner = Conn::connect(&d, Grant::Machine, PROTOCOL_VERSION).await;
    assert_eq!(owner.told().await, None);
    assert!(owner.sent_before_an_answer().await.is_empty());
    assert_eq!((off.checks(), none.checks()), (0, 0), "neither ever ran a check");
}
