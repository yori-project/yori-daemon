//! Invites and joining with a key code:
//! only an owner of the machine invites, as a viewer or an editor, for 1 s
//! to an hour; the invite is written down with only its code's hash, and
//! listed without it; a join's code is checked inside TLS, and one that is
//! wrong or expired is refused the same way, nothing recorded, after which
//! the address must wait; a right code with nobody waiting to confirm is
//! refused; a join both people confirm records a member, a no records
//! nothing and three revoke the invite; `invite rm` and a session's end
//! take invites away, telling whoever waits; invites outlive a restart;
//! and the key code is never logged. Every socket is on 127.0.0.1, every home a scratch one.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Config, Daemon, Grant, Launch, Log, SessionGrants, version};
use yori_net::DeviceKey;
use yori_net::code::KeyCode;
use yori_net::join::{Joining, WRONG_CODE};
use yori_net::quic::{Dialer, Timers};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, InviteEnd, InviteInfo, PROTOCOL_VERSION, Role, ServerMsg};

use crate::support;
use support::eventually;

const WAIT: Duration = Duration::from_secs(30);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\n").unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a daemon logged.
#[derive(Clone, Default)]
struct Logged(Arc<Mutex<Vec<String>>>);

impl Logged {
    fn all(&self) -> String {
        self.0.lock().unwrap().join("\n")
    }
}

/// A daemon in `home` listening on loopback at a port the OS picks, its log kept.
async fn daemon_in(home: &Path) -> (Arc<Daemon>, yori_daemon::network::OnTheNetwork, Logged) {
    let logged = Logged::default();
    let mut config = Config::new(Some(home.into()), None, version::info("invites"), Launch::InProcess);
    config.any_port = true;
    let into = logged.clone();
    config.log = Log::to(move |m| into.0.lock().unwrap().push(m.to_string()));
    let daemon = Daemon::start(config).await.unwrap();
    let on = daemon.listen_on_the_network();
    (daemon, on, logged)
}

/// A connection served in this process with `grant`, said hello on.
struct Local {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next: u64,
    /// What arrived that wasn't waited for, by channel.
    others: Vec<(u16, ServerMsg)>,
    /// The version it said hello in, whose shape it reads.
    version: u32,
}

impl Local {
    async fn new(daemon: &Arc<Daemon>, grant: Grant) -> Local {
        Local::speaking(daemon, grant, PROTOCOL_VERSION).await
    }

    /// A client of `version`, reading what it is sent in that version's shape.
    async fn speaking(daemon: &Arc<Daemon>, grant: Grant, version: u32) -> Local {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        drop(tokio::spawn(daemon.clone().serve(r, w, grant)));
        let (r, w) = tokio::io::split(ours);
        let mut c = Local { rd: proto::reader(r), wr: proto::writer(w), next: 0, others: Vec::new(), version };
        proto::send_hello(&mut c.wr, &Hello { version, name: "alice".into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut c.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        c
    }

    /// The next message, read in its version's shape.
    async fn recv(&mut self) -> (u16, ServerMsg) {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.unwrap().unwrap().unwrap();
        proto::decode_server_on(&frame, self.version).unwrap()
    }

    /// Ask on channel 0: the answer's channel and the answer (an error too).
    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> (u16, ServerMsg) {
        self.ask_on(0, msg).await
    }

    async fn ask_on(&mut self, channel: u16, msg: impl FnOnce(u64) -> ClientMsg) -> (u16, ServerMsg) {
        self.next += 1;
        let id = self.next;
        proto::send_on(&mut self.wr, channel, &msg(id)).await.unwrap();
        loop {
            let (c, m) = self.recv().await;
            if m.id() == Some(id) {
                return (c, m);
            }
            self.others.push((c, m));
        }
    }

    /// The next message on `channel` that `pick` takes.
    async fn next_on<T>(&mut self, channel: u16, mut pick: impl FnMut(&ServerMsg) -> Option<T>) -> T {
        if let Some(i) = self.others.iter().position(|(c, m)| *c == channel && pick(m).is_some()) {
            let (_, m) = self.others.remove(i);
            return pick(&m).unwrap();
        }
        loop {
            let (c, m) = self.recv().await;
            if c == channel
                && let Some(t) = pick(&m)
            {
                return t;
            }
        }
    }

    /// A session called after a fresh folder, with one `cat` in it.
    async fn session(&mut self, home: &Path, name: &str) -> String {
        self.session_kept(home, name, None).await
    }

    /// As [`Local::session`], its terminal kept (it comes back after a restart).
    async fn session_kept(&mut self, home: &Path, name: &str, keep: Option<bool>) -> String {
        let folder = home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.to_string_lossy().into_owned());
        let command = Some(vec!["cat".to_string()]);
        match self
            .ask(|id| ClientMsg::Create { id, name: None, command, cwd, cols: 80, rows: 24, keep, conversation: None })
            .await
        {
            (_, ServerMsg::Created { terminal, .. }) => terminal,
            other => panic!("{other:?}"),
        }
    }

    /// An invite: its channel, listing and key code.
    async fn invite(&mut self, session: &str, role: Role, expires: u32) -> (u16, InviteInfo, String) {
        match self.ask(|id| ClientMsg::Invite { id, session: session.into(), role, expires }).await {
            (c, ServerMsg::Inviting { invite, code: Some(code), .. }) => (c, invite, code),
            other => panic!("{other:?}"),
        }
    }

    async fn refused(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> String {
        match self.ask(msg).await {
            (_, ServerMsg::Error { message, .. }) => message,
            other => panic!("expected a refusal: {other:?}"),
        }
    }

    async fn invites(&mut self) -> Vec<InviteInfo> {
        match self.ask(|id| ClientMsg::Invites { id }).await {
            (_, ServerMsg::Invites { invites, .. }) => invites,
            other => panic!("{other:?}"),
        }
    }

    async fn members(&mut self) -> usize {
        match self.ask(|id| ClientMsg::Trust { id }).await {
            (_, ServerMsg::Trust { trust, .. }) => trust.members.len(),
            other => panic!("{other:?}"),
        }
    }

    /// Where the daemon listens on the network now.
    async fn listening(&mut self) -> Vec<String> {
        match self.ask(|id| ClientMsg::Net { id }).await {
            (_, ServerMsg::Net { net, .. }) => net.listening,
            other => panic!("{other:?}"),
        }
    }
}

/// The invites `trust.json` holds now, with their verifiers.
fn kept_invites(home: &Path) -> Vec<yori_net::trust::Invite> {
    match yori_net::trust::load(home) {
        yori_net::trust::TrustLoad::Read(t) => t.invites,
        other => panic!("{other:?}"),
    }
}

/// Each kept invite's verifier, as `trust.json` writes it.
fn verifiers(home: &Path) -> Vec<String> {
    kept_invites(home).iter().map(|i| i.code.expose().clone()).collect()
}

/// Try to join with `code` (as typed) at `at`, as the holder of `key`: why
/// it was refused.
async fn join_refused(at: &str, key: &DeviceKey, code: &str) -> String {
    let dialer = Dialer::new(key.clone(), Timers::default());
    let code = KeyCode::parse(code).unwrap();
    match timeout(WAIT, Joining::begin(&dialer, &[at.to_string()], &code, "kai")).await.unwrap() {
        Ok(_) => panic!("the code was taken"),
        Err(e) => format!("{e:#}"),
    }
}

#[tokio::test]
async fn only_an_owner_invites_as_a_viewer_or_an_editor_and_only_the_codes_hash_is_kept() {
    let home = Scratch::new();
    let (daemon, _on, logged) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    let terminal = alice.session(&home.0, "pair").await;
    assert!(alice.listening().await.is_empty(), "nobody to let in yet");
    let (channel, invite, code) = alice.invite("pair", Role::Editor, 600).await;
    assert_ne!(channel, 0, "on a channel of its own");
    assert_eq!((invite.role, invite.uses, invite.session_name.as_deref()), (Role::Editor, 1, Some("pair")));
    assert!(invite.waiting);
    KeyCode::parse(&code).unwrap();
    // Listening now, for whoever joins with it.
    assert!(!alice.listening().await.is_empty());
    // Listed, never with its code; and kept only as a hash.
    let listed = alice.invites().await;
    assert_eq!(listed, vec![invite.clone()]);
    let file = std::fs::read_to_string(home.0.join("trust.json")).unwrap();
    assert!(!file.contains(&code), "{file}");
    // Kept as a verifier salted for this invite, in a file only its user reads.
    let [kept] = kept_invites(&home.0).try_into().unwrap();
    let typed = KeyCode::parse(&code).unwrap();
    assert_eq!(kept.verifier(), Some(typed.verifier(&kept.salt().unwrap())));
    assert_eq!(kept.tag, typed.tag());
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(std::fs::metadata(home.0.join("trust.json")).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!logged.all().contains(kept.code.expose().as_str()), "the verifier is never logged");
    // Never logged: the invite is named by its id.
    assert!(!logged.all().contains(&code), "{}", logged.all());
    assert!(logged.all().contains(&yori_net::trust::show_id(invite.id)));

    // An owner of the machine only, a viewer or an editor only, for 1 s to an hour.
    for (session, role, expires, says) in [
        ("pair", Role::Owner, 600, "never an owner"),
        ("pair", Role::Viewer, 0, "1 s to 60 minutes"),
        ("pair", Role::Viewer, 3601, "1 s to 60 minutes"),
        ("nope", Role::Viewer, 600, "no session called"),
    ] {
        let why = alice.refused(|id| ClientMsg::Invite { id, session: session.into(), role, expires }).await;
        assert!(why.contains(says), "{why}");
    }
    let session = daemon.session_id("pair").unwrap();
    let grants = SessionGrants::default();
    grants.give(session, Role::Editor);
    let mut kai = Local::new(&daemon, Grant::Sessions(grants)).await;
    for why in [
        kai.refused(|id| ClientMsg::Invite { id, session: "pair".into(), role: Role::Viewer, expires: 60 }).await,
        kai.refused(|id| ClientMsg::Invites { id }).await,
        kai.refused(|id| ClientMsg::InviteRemove { id, invite: invite.id }).await,
        kai.refused(|id| ClientMsg::InviteWait { id, invite: invite.id }).await,
    ] {
        assert!(why.contains("only an owner of this machine"), "{why}");
    }
    assert_eq!(alice.invites().await.len(), 1, "nothing changed");
    drop(terminal);
}

#[tokio::test]
async fn a_wrong_or_expired_code_is_refused_the_same_way_with_nothing_recorded_and_guessing_waits() {
    let home = Scratch::new();
    let (daemon, _on, logged) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    // Two seconds, not one: an invite expires at a whole second, so one of
    // a second made just before a second turns could be taken away before
    // its verifier is read here.
    let (channel, _, code) = alice.invite("pair", Role::Viewer, 2).await;
    let mut secrets = verifiers(&home.0);
    // It expires: whoever waits is told, and it is taken away.
    let how = alice.next_on(channel, |m| match m {
        ServerMsg::InviteOver { how } => Some(how.clone()),
        _ => None,
    });
    assert_eq!(timeout(WAIT, how).await.unwrap(), InviteEnd::Expired, "told as a value");
    assert!(alice.invites().await.is_empty());
    // A machine with nobody else to let in stops listening at once, so a
    // join can't even reach it: it is tried here with another invite live.
    let (_other_channel, _, other) = alice.invite("pair", Role::Viewer, 600).await;
    // Where it listens again (on another port the OS picked).
    let at = alice.listening().await[0].clone();
    assert!(!verifiers(&home.0).contains(&secrets[0]), "the expired one's verifier is gone");
    secrets.extend(verifiers(&home.0));
    let kai = DeviceKey::generate().unwrap();
    let expired = join_refused(&at, &kai, &code).await;
    assert_eq!(expired, WRONG_CODE, "an expired code is refused as a wrong one is");
    assert_eq!(alice.members().await, 0, "nothing recorded");
    // The address waits after a wrong code, even with the right one.
    let waits = join_refused(&at, &kai, &other).await;
    assert!(waits.contains("try again in"), "{waits}");
    assert!(!logged.all().contains(&code) && !logged.all().contains(&other), "{}", logged.all());
    // Nor their verifiers.
    for v in &secrets {
        assert!(!logged.all().contains(v.as_str()), "{}", logged.all());
    }

    // On another machine (its own limits), a code nobody made is refused
    // in exactly the same words.
    let elsewhere = Scratch::new();
    let (other_daemon, _other_on, _) = daemon_in(&elsewhere.0).await;
    let mut bob = Local::new(&other_daemon, Grant::Machine).await;
    bob.session(&elsewhere.0, "demo").await;
    bob.invite("demo", Role::Viewer, 600).await;
    let at = bob.listening().await[0].clone();
    let wrong = KeyCode::generate().unwrap().expose().to_string();
    assert_eq!(join_refused(&at, &kai, &wrong).await, WRONG_CODE);

    assert_eq!(bob.members().await, 0);
}

#[tokio::test]
async fn a_right_code_with_nobody_waiting_to_confirm_it_is_refused() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (channel, invite, code) = alice.invite("pair", Role::Editor, 600).await;
    let at = alice.listening().await[0].clone();
    // She stops waiting: the invite stays live, but nobody can confirm it.
    let (_, closed) = {
        proto::send_on(&mut alice.wr, channel, &ClientMsg::Close).await.unwrap();
        (0, alice.next_on(channel, |m| matches!(m, ServerMsg::Closed).then_some(())).await)
    };
    let _: () = closed;
    assert!(!alice.invites().await[0].waiting);
    let why = join_refused(&at, &DeviceKey::generate().unwrap(), &code).await;
    assert!(why.contains("nobody is there to let you in"), "{why}");
    assert_eq!(alice.members().await, 0);
    // Waiting again from another connection (after a restart, say) is allowed.
    let mut again = Local::new(&daemon, Grant::Machine).await;
    let (c, m) = again.ask(|id| ClientMsg::InviteWait { id, invite: invite.id }).await;
    assert!(matches!(m, ServerMsg::Inviting { code: None, .. }), "{m:?}");
    assert_ne!(c, 0);
    // Only one connection waits at a time.
    let why = alice.refused(|id| ClientMsg::InviteWait { id, invite: invite.id }).await;
    assert!(why.contains("already confirms"), "{why}");
}

#[tokio::test]
async fn invite_rm_takes_an_invite_away_and_whoever_waits_is_told() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    // A client of 19 waits on one, told in words; this version's on
    // another, told as a value, with its time left by this machine's clock.
    let mut old = Local::speaking(&daemon, Grant::Machine, 19).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (on_old, by_old, _) = old.invite("pair", Role::Viewer, 600).await;
    assert_eq!(by_old.expires_in, None, "19's shape");
    let (channel, invite, _) = alice.invite("pair", Role::Viewer, 600).await;
    assert!(invite.expires_in.is_some_and(|left| (590..=600).contains(&left)), "{invite:?}");
    for id in [by_old.id, invite.id] {
        assert!(matches!(
            alice.ask(|r| ClientMsg::InviteRemove { id: r, invite: id }).await,
            (0, ServerMsg::Done { .. })
        ));
    }
    let why = old.next_on(on_old, |m| match m {
        ServerMsg::InviteEnded { why } => Some(why.clone()),
        _ => None,
    });
    assert!(timeout(WAIT, why).await.unwrap().contains("taken away"));
    let how = alice.next_on(channel, |m| match m {
        ServerMsg::InviteOver { how } => Some(how.clone()),
        _ => None,
    });
    assert_eq!(timeout(WAIT, how).await.unwrap(), InviteEnd::Revoked);
    assert!(alice.invites().await.is_empty());
    let why = alice.refused(|id| ClientMsg::InviteRemove { id, invite: invite.id }).await;
    assert!(why.contains("no invite"), "{why}");
    // Nothing else to let in: it no longer listens.
    assert!(alice.listening().await.is_empty());
}

#[tokio::test]
async fn a_code_taken_away_where_no_invite_is_live_is_refused_in_invite_words_never_as_a_pairing() {
    // The owner's sign-off run: after
    // `yori invite rm`, the code was refused with "nobody is pairing with
    // this machine now: run `yori pair` on it first". A machine with no
    // live invite takes `yori-pair` for a pairing and refuses it before
    // reading anything; the joiner says that as a wrong code, which is
    // all the refusal tells (no more about whether the code ever was).
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    // A device trusted, so it still listens once the invite is gone.
    let laptop = DeviceKey::generate().unwrap();
    let key = *laptop.public().as_bytes();
    let trusted = alice.ask(|id| ClientMsg::TrustAdd { id, key, name: "laptop".into() }).await;
    assert!(matches!(trusted.1, ServerMsg::Trusted { .. }), "{trusted:?}");
    let (_, invite, code) = alice.invite("pair", Role::Viewer, 600).await;
    let removed = alice.ask(|id| ClientMsg::InviteRemove { id, invite: invite.id }).await;
    assert!(matches!(removed, (0, ServerMsg::Done { .. })), "{removed:?}");
    assert!(alice.invites().await.is_empty());
    let at = alice.listening().await[0].clone();
    let kai = DeviceKey::generate().unwrap();
    let why = join_refused(&at, &kai, &code).await;
    assert_eq!(why, WRONG_CODE);
    assert!(why.contains("taken away") && why.contains("ask whoever invited you"), "{why}");
    assert!(!why.contains("pair"), "{why}");
    // With a pairing window open, which a join reaches then: the same.
    let (_, opened) = alice.ask(|id| ClientMsg::PairOpen { id }).await;
    assert!(matches!(opened, ServerMsg::Pairing { .. }), "{opened:?}");
    let at = alice.listening().await[0].clone();
    assert_eq!(join_refused(&at, &kai, &code).await, WRONG_CODE);
    assert_eq!(alice.members().await, 0, "nothing recorded");
}

#[tokio::test]
async fn a_removed_session_takes_its_invites_and_its_members_roles_with_it() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    let terminal = alice.session(&home.0, "pair").await;
    alice.session(&home.0, "api").await;
    let (channel, _, _) = alice.invite("pair", Role::Viewer, 600).await;
    alice.invite("api", Role::Viewer, 600).await;
    let (pair, api) = (daemon.session_id("pair").unwrap(), daemon.session_id("api").unwrap());
    let (kai, vera) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    daemon.trust_member(&kai, "kai", pair, Role::Editor).await.unwrap();
    daemon.trust_member(&kai, "kai", api, Role::Viewer).await.unwrap();
    daemon.trust_member(&vera, "vera", pair, Role::Viewer).await.unwrap();
    assert_eq!(alice.members().await, 2);
    // Its terminal ends and is removed: the session is gone.
    alice.ask(|id| ClientMsg::Kill { id, terminal: terminal.clone() }).await;
    eventually(WAIT, async || match alice.ask(|id| ClientMsg::Remove { id, terminal: terminal.clone() }).await {
        (_, ServerMsg::Done { .. }) => Ok(()),
        (_, other) => Err(other),
    })
    .await
    .unwrap_or_else(|last| panic!("never removed: {last:?}"));
    let how = alice.next_on(channel, |m| match m {
        ServerMsg::InviteOver { how } => Some(how.clone()),
        _ => None,
    });
    assert_eq!(timeout(WAIT, how).await.unwrap(), InviteEnd::SessionEnded);
    let left = alice.invites().await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].session, api);
    let trust = match alice.ask(|id| ClientMsg::Trust { id }).await {
        (_, ServerMsg::Trust { trust, .. }) => trust,
        other => panic!("{other:?}"),
    };
    assert_eq!(trust.members.len(), 1, "vera had nothing else: {:?}", trust.members);
    assert_eq!(trust.members[0].sessions.len(), 1);
    assert_eq!(trust.members[0].sessions[0].session, api);
}

#[tokio::test]
async fn an_invite_outlives_a_restart_and_can_be_waited_on_again() {
    let home = Scratch::new();
    let invite = {
        let (daemon, _on, _) = daemon_in(&home.0).await;
        let mut alice = Local::new(&daemon, Grant::Machine).await;
        // Kept: its session comes back after the restart, as a real one's
        // does (its holder outlives the daemon there).
        alice.session_kept(&home.0, "pair", Some(true)).await;
        let (_, invite, _) = alice.invite("pair", Role::Editor, 600).await;
        invite
    };
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    let listed = alice.invites().await;
    assert_eq!(listed.len(), 1);
    assert_eq!((listed[0].id, listed[0].role, listed[0].waiting), (invite.id, Role::Editor, false));
    assert!(!alice.listening().await.is_empty(), "a live invite: someone may join");
    let (_, m) = alice.ask(|id| ClientMsg::InviteWait { id, invite: invite.id }).await;
    assert!(matches!(m, ServerMsg::Inviting { .. }), "{m:?}");
}

/// The join asked about on `channel`: its id and the code shown there.
async fn asked(alice: &mut Local, channel: u16) -> (u64, String, String) {
    alice
        .next_on(channel, |m| match m {
            ServerMsg::JoinAsked { join, name, code, .. } => Some((*join, name.clone(), code.clone())),
            _ => None,
        })
        .await
}

#[tokio::test]
async fn a_join_both_people_confirm_records_a_member_and_no_secret_reaches_the_log() {
    both_confirm_a_join(|dialer| dialer).await;
}

#[tokio::test]
async fn a_join_from_a_dialer_of_0_1_1_both_people_confirm_records_a_member_as_well() {
    both_confirm_a_join(|dialer| dialer.offering(crate::pairing::LEGACY_PAIRING)).await;
}

/// Kai joins by a key code, dialing with the dialer `dialing` makes, and
/// both people confirm: a member by his key, the invite used up, and
/// nothing secret logged.
async fn both_confirm_a_join(dialing: impl FnOnce(Dialer) -> Dialer) {
    let home = Scratch::new();
    let (daemon, _on, logged) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (channel, _, code) = alice.invite("pair", Role::Editor, 600).await;
    let at = alice.listening().await[0].clone();
    let kai = DeviceKey::generate().unwrap();
    let dialer = dialing(Dialer::new(kai.clone(), Timers::default()));
    let typed = KeyCode::parse(&code).unwrap();
    let secrets = verifiers(&home.0);
    let joining = timeout(WAIT, Joining::begin(&dialer, std::slice::from_ref(&at), &typed, "kai")).await.unwrap();
    let joining = joining.unwrap();
    let digits = joining.code().digits();
    // Alice is asked, by the key Kai proved, with the code his screen shows.
    let (join, name, shown) = asked(&mut alice, channel).await;
    assert_eq!((name.as_str(), shown.as_str()), ("kai", digits.as_str()));
    let confirming = tokio::spawn(joining.confirm(true));
    let (_, done) = alice.ask_on(channel, |id| ClientMsg::ConfirmJoin { id, join, yes: true }).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    let joined = timeout(WAIT, confirming).await.unwrap().unwrap().unwrap();
    assert_eq!((joined.session_name.as_str(), joined.role), ("pair", yori_net::trust::TrustRole::Editor));
    // The machine as it calls itself, by the key TLS proved.
    let me = match alice.ask(|id| ClientMsg::Key { id, new: false }).await {
        (_, ServerMsg::Key { key, .. }) => key,
        other => panic!("{other:?}"),
    };
    assert_eq!((joined.machine.as_str(), *joined.key.as_bytes()), (me.name.as_str(), me.key));
    let outcome = alice.next_on(channel, |m| match m {
        ServerMsg::JoinEnded { join: j, outcome } if *j == join => Some(outcome.clone()),
        _ => None,
    });
    assert_eq!(timeout(WAIT, outcome).await.unwrap(), yori_proto::JoinOutcome::LetIn);
    // A member now, by key, the invite used up.
    let trust = match alice.ask(|id| ClientMsg::Trust { id }).await {
        (_, ServerMsg::Trust { trust, .. }) => trust,
        other => panic!("{other:?}"),
    };
    assert_eq!(trust.members.len(), 1);
    assert_eq!(trust.members[0].key, *kai.public().as_bytes());
    assert!(alice.invites().await.is_empty());
    // Used: its verifier is gone from the file at once.
    assert!(verifiers(&home.0).is_empty());
    // Nothing secret was logged: not the code, nor its verifier.
    let log = logged.all();
    assert!(log.contains("joined pair as an editor"), "{log}");
    for secret in std::iter::once(code.clone()).chain(secrets) {
        assert!(!log.contains(&secret), "the log holds a secret: {log}");
    }
}

#[tokio::test]
async fn a_no_records_nothing_and_three_failed_joins_revoke_the_invite() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (channel, _, code) = alice.invite("pair", Role::Viewer, 600).await;
    let at = alice.listening().await[0].clone();
    let typed = KeyCode::parse(&code).unwrap();
    for n in 1..=3 {
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
        let joining = timeout(WAIT, Joining::begin(&dialer, std::slice::from_ref(&at), &typed, "mallory")).await;
        let joining = joining.unwrap().unwrap();
        let (join, _, _) = asked(&mut alice, channel).await;
        let confirming = tokio::spawn(joining.confirm(true));
        alice.ask_on(channel, |id| ClientMsg::ConfirmJoin { id, join, yes: false }).await;
        let why = timeout(WAIT, confirming).await.unwrap().unwrap().unwrap_err().to_string();
        assert!(why.contains("the codes didn't match: nothing was recorded"), "{why}");
        // Alice is told once the failure is written down.
        let ended = alice.next_on(channel, |m| match m {
            ServerMsg::JoinEnded { join: j, outcome } if *j == join => Some(outcome.clone()),
            _ => None,
        });
        assert!(matches!(timeout(WAIT, ended).await.unwrap(), yori_proto::JoinOutcome::Refused(_)));
        assert_eq!(alice.members().await, 0, "nothing recorded");
        if n < 3 {
            assert_eq!(alice.invites().await[0].failures, n, "not used up, but counted");
        }
    }
    let how = alice.next_on(channel, |m| match m {
        ServerMsg::InviteOver { how } => Some(how.clone()),
        _ => None,
    });
    assert_eq!(timeout(WAIT, how).await.unwrap(), InviteEnd::Failed);
    assert!(alice.invites().await.is_empty());
}

#[tokio::test]
async fn joins_at_once_from_one_address_get_one_try_between_them() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    alice.invite("pair", Role::Viewer, 600).await;
    let at = alice.listening().await[0].clone();
    // Eight wrong codes at once, all from 127.0.0.1: a fixed, small bound.
    // (The transport takes at most 4 handshakes from one address at once:
    // past that some are turned away before they reach the limit here.)
    let tries = (0..8).map(|_| {
        let at = at.clone();
        tokio::spawn(async move {
            let code = KeyCode::generate().unwrap();
            let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
            match timeout(WAIT, Joining::begin(&dialer, &[at], &code, "mallory")).await.unwrap() {
                Ok(_) => panic!("a made-up code was taken"),
                Err(e) => format!("{e:#}"),
            }
        })
    });
    let said: Vec<String> = futures_util::future::join_all(tries).await.into_iter().map(|r| r.unwrap()).collect();
    let checked = said.iter().filter(|w| w.as_str() == WRONG_CODE).count();
    assert_eq!(checked, 1, "only one try was checked: {said:#?}");
    assert!(
        said.iter().filter(|w| w.as_str() != WRONG_CODE).all(|w| {
            w.contains("being checked")
                || w.contains("try again in")
                || w.contains("too busy")
                || w.contains("saying what they are for")
                || w.contains("saying what it is for")
        }),
        "{said:#?}"
    );
    assert_eq!(alice.members().await, 0);
}

#[tokio::test]
async fn invites_and_members_of_a_session_gone_by_the_next_start_go_too() {
    let home = Scratch::new();
    // A store naming session 42, which no daemon here will bring back.
    let mut t = yori_net::Trust::default();
    t.add_invite(42, yori_net::trust::TrustRole::Viewer, u64::MAX / 2).unwrap();
    let kai = DeviceKey::generate().unwrap().public();
    t.give(kai, "kai", 42, yori_net::trust::TrustRole::Editor, None, 0).unwrap();
    yori_net::trust::save(&home.0, &t).unwrap();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    assert!(alice.invites().await.is_empty());
    assert_eq!(alice.members().await, 0);
    assert!(kept_invites(&home.0).is_empty(), "written down too");
}

/// Say hello on `yori` at `at` as the holder of `key`, expecting `server`:
/// whether it was welcomed, or why not.
async fn welcomed(at: &str, server: yori_net::PublicKey, key: &DeviceKey) -> Result<(), String> {
    let dialer = Dialer::new(key.clone(), Timers::default());
    let expect = yori_net::tls::Expect::Key(server);
    let conn =
        dialer.dial("studio", &[at.to_string()], expect, yori_net::quic::ALPN).await.map_err(|e| e.to_string())?;
    let (send, recv) = conn.open_stream().await.map_err(|e| format!("{e:#}"))?;
    let (mut rd, mut wr) = (proto::reader(recv), proto::writer(send));
    proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "laptop".into() }).await.unwrap();
    match timeout(WAIT, proto::recv_greeting(&mut rd)).await {
        Ok(Ok(Some(Greeting::Welcome(_)))) => Ok(()),
        _ => Err(match timeout(WAIT, conn.closed()).await {
            Ok(why) => format!("{why:?}"),
            Err(_) => "no answer".into(),
        }),
    }
}

#[tokio::test]
async fn strangers_dialing_yori_pair_never_take_a_trusted_keys_place() {
    // With an invite live, 64 `yori-pair` connections that
    // open no stream once held every place, and a trusted key was turned
    // away. Now they have places of their own, and are turned away at once
    // past the few being read.
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    alice.invite("pair", Role::Viewer, 600).await;
    let laptop = DeviceKey::generate().unwrap();
    let key = *laptop.public().as_bytes();
    let trusted = alice.ask(|id| ClientMsg::TrustAdd { id, key, name: "laptop".into() }).await;
    assert!(matches!(trusted.1, ServerMsg::Trusted { .. }), "{trusted:?}");
    let at = alice.listening().await[0].clone();
    let server = match alice.ask(|id| ClientMsg::Key { id, new: false }).await {
        (_, ServerMsg::Key { key, .. }) => yori_net::PublicKey::from_bytes(key.key).unwrap(),
        other => panic!("{other:?}"),
    };
    // 64 strangers on `yori-pair`, none opening a stream, all kept open.
    let mut held = Vec::new();
    for _ in 0..yori_net::quic::CONNECTIONS {
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
        let expect = yori_net::tls::Expect::Any;
        if let Ok(c) = dialer.dial("studio", std::slice::from_ref(&at), expect, yori_net::quic::ALPN_PAIR).await {
            held.push(c);
        }
    }
    // The trusted key is still let in.
    welcomed(&at, server, &laptop).await.expect("the laptop's key is let in");
    drop(held);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_is_announced_with_its_codes_tag_before_its_code_is_answered() {
    // S-054's flake: `yori join` typed as soon as the code was shown browsed
    // once, before the inviting machine had said the code's tag on the LAN.
    // Now the announcement has been sent by the time the code is answered,
    // so a browse sent after it (into the same socket) finds it. (On more
    // than one thread, as a daemon runs: on one, the task announcing ran
    // before the answer was read anyway.)
    use yori_net::nearby::{LanMsg, MAX_DATAGRAM};
    let lan = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    lan.set_nonblocking(true).unwrap();
    let home = Scratch::new();
    let mut config = Config::new(Some(home.0.clone()), None, version::info("invites"), Launch::InProcess);
    config.any_port = true;
    config.lan = yori_net::nearby::Lan::test(lan.local_addr().unwrap()).unwrap();
    let daemon = Daemon::start(config).await.unwrap();
    let _on = daemon.listen_on_the_network();
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (_, _, code) = alice.invite("pair", Role::Viewer, 600).await;
    let tag = KeyCode::parse(&code).unwrap().tag();
    // What has reached the LAN already, without waiting for anything more.
    let mut said = Vec::new();
    let mut buf = vec![0u8; MAX_DATAGRAM];
    while let Ok((n, _)) = lan.recv_from(&mut buf) {
        said.push(LanMsg::decode(&buf[..n]));
    }
    let announced = said.iter().rev().find_map(|m| match m {
        Some(LanMsg::Announce(r)) => r.read(),
        _ => None,
    });
    assert_eq!(announced.and_then(|r| r.tag), Some(tag), "{said:?}");
}

#[tokio::test]
async fn a_dialer_from_before_0_1_1_is_told_to_update_and_its_address_needn_t_wait() {
    use tokio::io::AsyncWriteExt;
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (channel, _, code) = alice.invite("pair", Role::Viewer, 600).await;
    let at = alice.listening().await[0].clone();
    let dialer =
        Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).offering(crate::pairing::LEGACY_PAIRING);
    let conn = dialer
        .dial("studio", std::slice::from_ref(&at), yori_net::tls::Expect::Any, yori_net::quic::ALPN_PAIR)
        .await
        .unwrap();
    let (mut send, recv) = conn.open_stream().await.unwrap();
    // Legacy's `Hello` at pairing version 2, to pair, every text empty and
    // no addresses: its variant, the version, the purpose's variant and
    // `both`, and each text and list's length.
    let hello = [0, 2, 0, 0, 0, 0, 0];
    send.write_all(&[&(hello.len() as u32).to_be_bytes()[..], &hello].concat()).await.unwrap();
    let mut wire = yori_net::pair::Wire::new(yori_proto::major::Major::Legacy, recv, send);
    let yori_net::pair::Msg::Refused(told) = wire.recv().await.unwrap() else { panic!("not refused") };
    assert!(told.contains("update yori on the device that dialed"), "{told}");
    let _ = timeout(WAIT, conn.closed()).await;
    // It said something: the next join from its address is read at once.
    let typed = KeyCode::parse(&code).unwrap();
    let joining = timeout(WAIT, Joining::begin(&dialer, std::slice::from_ref(&at), &typed, "kai")).await.unwrap();
    let _joining = joining.unwrap();
    asked(&mut alice, channel).await;
}

#[tokio::test]
async fn a_salt_asked_for_with_no_proof_counts_as_a_try() {
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (_, _, code) = alice.invite("pair", Role::Viewer, 600).await;
    let at = alice.listening().await[0].clone();
    let typed = KeyCode::parse(&code).unwrap();
    // Hello naming the code's tag, the salt taken, and no proof sent.
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let conn = dialer
        .dial("studio", std::slice::from_ref(&at), yori_net::tls::Expect::Any, yori_net::quic::ALPN_PAIR)
        .await
        .unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    let mut wire = yori_net::pair::Wire::new(conn.major().unwrap(), recv, send);
    let hello = yori_net::pair::Hello {
        purpose: yori_net::pair::Purpose::Join { tag: typed.tag() },
        name: "mallory".into(),
        user: String::new(),
        addresses: Vec::new(),
        capabilities: Vec::new(),
    };
    wire.send(&yori_net::pair::Msg::Hello(hello)).await.unwrap();
    assert!(matches!(wire.recv().await.unwrap(), yori_net::pair::Msg::Salt(_)));
    wire.send(&yori_net::pair::Msg::Confirm(true)).await.unwrap();
    let _ = timeout(WAIT, conn.closed()).await;
    // So the next try from that address, even with the right code, waits.
    let why = join_refused(&at, &DeviceKey::generate().unwrap(), &code).await;
    assert!(why.contains("try again in"), "{why}");
}

#[tokio::test]
async fn four_addresses_that_stall_keep_no_right_join_out_and_the_inviter_is_told() {
    // Stallers from 4 addresses, each opening no stream
    // and dialing again at once, held every reader and turned away 23 of
    // 23 right joins over 12 s, unseen. Now an address that stalled waits
    // before it is read again, and whoever waits at `yori invite` is told.
    let stallers: Vec<std::net::Ipv4Addr> = (2..=5).map(|n| std::net::Ipv4Addr::new(127, 0, 0, n)).collect();
    if std::net::UdpSocket::bind((stallers[0], 0)).is_err() {
        // Not every OS answers on all of 127/8 (macOS: only 127.0.0.1).
        eprintln!("skipped: no 127.0.0.2 to dial from here");
        return;
    }
    let home = Scratch::new();
    let (daemon, _on, logged) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (channel, _, code) = alice.invite("pair", Role::Editor, 600).await;
    let at = alice.listening().await[0].clone();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Each staller says so once it is first let in.
    let (placed, mut in_place) = tokio::sync::mpsc::unbounded_channel();
    let mut tasks = Vec::new();
    for ip in stallers.iter().copied() {
        let (stop, at, mut placed) = (stop.clone(), at.clone(), Some(placed.clone()));
        tasks.push(tokio::spawn(async move {
            let bind: yori_net::quic::Binder = Arc::new(move |_| std::net::UdpSocket::bind((ip, 0)));
            let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).binding(bind);
            // Bounded: at most 3000 dials each, dialing again at once (5 ms),
            // so each takes its place back the moment it is freed.
            for _ in 0..3000 {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let expect = yori_net::tls::Expect::Any;
                if let Ok(c) = dialer.dial("studio", std::slice::from_ref(&at), expect, yori_net::quic::ALPN_PAIR).await
                {
                    if let Some(placed) = placed.take() {
                        let _ = placed.send(());
                    }
                    // No stream, no `Hello`: held until it is closed.
                    let _ = timeout(Duration::from_secs(5), c.closed()).await;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }));
    }
    // The stallers take every reader first.
    for _ in &stallers {
        timeout(WAIT, in_place.recv()).await.expect("a staller let in").unwrap();
    }
    let kai = DeviceKey::generate().unwrap();
    let dialer = Dialer::new(kai, Timers::default());
    let typed = KeyCode::parse(&code).unwrap();
    let started = std::time::Instant::now();
    let mut turned_away = Vec::new();
    let joining = loop {
        assert!(started.elapsed() < WAIT, "no right join got in within {WAIT:?}: {turned_away:?}");
        match timeout(WAIT, Joining::begin(&dialer, std::slice::from_ref(&at), &typed, "kai")).await.unwrap() {
            Ok(j) => break j,
            Err(e) => turned_away.push(format!("{e:#}")),
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    // Alice is asked, and told of those turned away, before she answers.
    let (join, _, _) = asked(&mut alice, channel).await;
    let told = alice.next_on(channel, |m| match m {
        ServerMsg::PairNotice { why } => Some(why.clone()),
        _ => None,
    });
    let told = timeout(WAIT, told).await.expect("the inviter is told");
    assert!(told.contains("were turned away"), "{told}");
    let confirming = tokio::spawn(joining.confirm(true));
    let (_, done) = alice.ask_on(channel, |id| ClientMsg::ConfirmJoin { id, join, yes: true }).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    timeout(WAIT, confirming).await.unwrap().unwrap().expect("kai joined");
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    for t in tasks {
        let _ = timeout(WAIT, t).await;
    }
    let log = logged.all();
    assert!(log.contains("were turned away"), "{log}");
    assert!(!log.contains(&code), "the log holds the code");
}

/// A member whose only session ends over the network is told why its chat
/// ended and that this machine trusts its key no more, and so dials it no
/// more, though nobody is left to listen for (#231): the daemon goes on
/// listening until every connection cut off has been told.
#[tokio::test]
async fn a_member_whose_only_session_ends_is_told_the_session_ended_and_refused_never_left_redialing() {
    use yori_net::quic::Ended;
    let home = Scratch::new();
    let (daemon, _on, _) = daemon_in(&home.0).await;
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    let terminal = alice.session(&home.0, "pair").await;
    let pair = daemon.session_id("pair").unwrap();
    let kai = DeviceKey::generate().unwrap();
    daemon.trust_member(&kai.public(), "kai", pair, Role::Editor).await.unwrap();
    let at = alice.listening().await[0].clone();
    let server = match alice.ask(|id| ClientMsg::Key { id, new: false }).await {
        (_, ServerMsg::Key { key, .. }) => yori_net::PublicKey::from_bytes(key.key).unwrap(),
        other => panic!("{other:?}"),
    };
    let dialer = Dialer::new(kai.clone(), Timers::default());
    let expect = yori_net::tls::Expect::Key(server);
    let conn = dialer.dial("studio", &[at], expect, yori_net::quic::ALPN).await.unwrap();
    let (send, recv) = conn.open_stream().await.unwrap();
    let (mut rd, mut wr) = (proto::reader(recv), proto::writer(send));
    proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "kai".into() }).await.unwrap();
    let greeted = timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap();
    assert!(matches!(greeted, Ok(Some(Greeting::Welcome(_)))), "{greeted:?}");
    proto::send_on(&mut wr, 0, &ClientMsg::ChatWatch { id: 1, session: "pair".into() }).await.unwrap();
    let watching = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut rd)).await.unwrap().unwrap();
    assert!(matches!(watching, Some((_, ServerMsg::ChatWatching { .. }))), "{watching:?}");
    // Everything Kai is sent, read as it comes, until the connection ends.
    let reading = tokio::spawn(async move {
        let mut told = Vec::new();
        while let Ok(Some((_, msg))) = proto::recv_on::<_, ServerMsg>(&mut rd).await {
            told.push(msg);
        }
        told
    });

    // The session's last terminal ends and is removed, by another of
    // Alice's connections: the session goes, and Kai is cut off. Kai's
    // connection is held before anything of it is torn down.
    let pause = daemon.pause_before_cut_off();
    let removing = tokio::spawn({
        let daemon = daemon.clone();
        async move {
            let mut other = Local::new(&daemon, Grant::Machine).await;
            other.ask(|id| ClientMsg::Kill { id, terminal: terminal.clone() }).await;
            // Until it has exited: refused while it runs.
            loop {
                match other.ask(|id| ClientMsg::Remove { id, terminal: terminal.clone() }).await {
                    (_, ServerMsg::Done { .. }) => break,
                    _ => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        }
    });
    timeout(WAIT, pause.reached.notified()).await.expect("Kai was never cut off");
    // Nobody is left to let in, and it listens still, until Kai is told.
    assert!(!alice.listening().await.is_empty(), "stopped listening before Kai was told why");
    pause.go.notify_one();
    let told = timeout(WAIT, reading).await.expect("the connection never ended").unwrap();
    let ended = told.iter().any(|msg| matches!(msg, ServerMsg::ChatEnded(proto::ChatEnd::SessionEnded)));
    assert!(ended, "never told the session ended: {told:?}");
    let last = matches!(told.last(), Some(ServerMsg::LetInNoMore { why }) if why.contains("your key"));
    assert!(last, "not told it is let in no more as its last message, on its stream: {told:?}");
    match timeout(WAIT, conn.closed()).await.unwrap() {
        Ended::Refused(why) => assert!(why.contains("your key"), "{why}"),
        other => panic!("closed without saying why, to be dialed again for nothing: {other:?}"),
    }
    timeout(WAIT, removing).await.unwrap().unwrap();
    // Told, it listens no more: nobody is left to let in.
    eventually(WAIT, async || {
        let listening = alice.listening().await;
        if listening.is_empty() { Ok(()) } else { Err(listening) }
    })
    .await
    .unwrap_or_else(|still| panic!("still listening, its closing never let go: {still:?}"));
}

mod broken_off;
mod joiner_told;

#[tokio::test]
async fn an_invite_that_expired_before_another_was_made_is_still_told_over_to_whoever_waits() {
    // Making an invite took expired ones away by itself, saying nothing,
    // so the one place that tells an expired invite's waiter (the daemon's
    // expiry) found nothing to tell, and that waiter waited for ever. The
    // daemon here takes invites away only once it is told to listen, so
    // the second invite is made with the first expired and still there.
    let home = Scratch::new();
    let mut config = Config::new(Some(home.0.clone()), None, version::info("invites"), Launch::InProcess);
    config.any_port = true;
    let daemon = Daemon::start(config).await.unwrap();
    let mut alice = Local::new(&daemon, Grant::Machine).await;
    alice.session(&home.0, "pair").await;
    let (channel, _, _) = alice.invite("pair", Role::Viewer, 1).await;
    let expired = eventually(WAIT, async || if alice.invites().await.is_empty() { Ok(()) } else { Err(()) }).await;
    assert!(expired.is_ok(), "the first invite never expired");
    alice.invite("pair", Role::Viewer, 600).await;
    let _on = daemon.listen_on_the_network();
    let how = alice.next_on(channel, |m| match m {
        ServerMsg::InviteOver { how } => Some(how.clone()),
        _ => None,
    });
    assert_eq!(timeout(WAIT, how).await.expect("its waiter was never told"), InviteEnd::Expired);
}
