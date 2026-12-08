//! When a client tells its home's daemon that another machine was reached: one
//! rule for every client that holds a connection to another machine, the app's
//! (through [`crate::Client`]) and the command line's own ([`keep_home_told`]).
//!
//! It is told as the machine is reached (said hello there), then about
//! once every [`REACHED_EVERY`] while it answers, and as a connection that
//! answered to its end ends; one closed with a refusal is told as that,
//! never as reached. Its daemon writes the time at most every
//! [`yori_proto::MACHINE_SEEN_EVERY`] seconds per machine however many
//! clients say it, so it is kept to within about a minute of the last
//! answer however the client ends (a crash, a machine put to sleep), never
//! once per keepalive.

pub mod dial;
pub mod joining;

use std::path::PathBuf;
use std::time::Duration;
use tokio::time::Instant;
use yori_net::quic::{Ended, Hearing, Path, not_answering};
use yori_proto::ClientMsg;
use yori_proto::relay::{MachineRelayChange, RelayAsk};

/// How often a client tells its home's daemon that a machine it holds a
/// connection to still answers.
pub const REACHED_EVERY: Duration = Duration::from_secs(60);

/// What a client tells its home's daemon of a machine it dials: it
/// refused this home's key, saying why, or a reach of its kind (only one that
/// got in forgets a refusal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// It refused this home's key, saying this (`MachineReached`).
    Refused(String),
    /// It was reached so (`ReachedMachine`, or to an older daemon
    /// `MachineReached` with no refusal).
    Reached(yori_proto::ReachKind),
    /// Its home relay is this now, as it told this client, or it has none,
    /// and why (the relay's `MachineRelay`). Nothing is told to a daemon from
    /// before relays, which keeps none.
    HomeRelay(Result<String, yori_proto::relay::NoRelay>),
    /// This home dials it through its home relay from now on, or only at
    /// its addresses (the relay's `MachineRelay`).
    DialThroughRelay(bool),
    /// These are the addresses it told this client last, inside a
    /// connection through its relay (the relay's `MachineRelay`). Nothing is
    /// told to a daemon from before relays.
    Addresses(Vec<String>),
}

impl Told {
    /// What tells a daemon that can do `capabilities` this of the machine
    /// with `key`, as request 1; `None` when that daemon keeps no such
    /// thing, and refused when it can't do what its owner asked for.
    pub(crate) fn ask(self, key: [u8; 32], capabilities: &[String]) -> Result<Option<ClientMsg>, crate::Error> {
        let can = |capability: &str| capabilities.iter().any(|have| have == capability);
        match self {
            Told::Refused(why) => Ok(Some(ClientMsg::MachineReached { id: 1, key, refused: Some(why) })),
            Told::Reached(kind) if can("reach-kind") => Ok(Some(ClientMsg::ReachedMachine { id: 1, key, kind })),
            Told::Reached(_) => Ok(Some(ClientMsg::MachineReached { id: 1, key, refused: None })),
            Told::HomeRelay(relay) => about_its_relay(key, MachineRelayChange::Home(relay), can("relay")),
            Told::DialThroughRelay(on) => about_its_relay(key, MachineRelayChange::Dial(on), can("relay")),
            Told::Addresses(told) => about_its_relay(key, MachineRelayChange::Told(told), can("relay")),
        }
    }
}

/// What tells a daemon `change` to the relay of the machine with `key`,
/// when it keeps machines' relays (`keeps`). One from before relays is
/// told nothing of a machine's home relay, and can't do what its owner
/// chose.
fn about_its_relay(key: [u8; 32], change: MachineRelayChange, keeps: bool) -> Result<Option<ClientMsg>, crate::Error> {
    match (keeps, &change) {
        (false, MachineRelayChange::Home(_) | MachineRelayChange::Told(_)) => return Ok(None),
        (false, MachineRelayChange::Dial(_)) => {
            return Err(crate::Error::NotAnswered("this home's daemon is from before relays: update it first".into()));
        }
        (true, _) => {}
    }
    let who = yori_net::PublicKey::from_bytes(key).map_err(|e| crate::Error::NotAnswered(format!("{e:#}")))?;
    Ok(Some(ClientMsg::Relay(RelayAsk::MachineRelay { id: 1, who: who.to_string(), change })))
}

/// What to tell as a connection to another machine ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtEnd {
    /// It answered to its end (it closed saying nothing, this client
    /// closed it, or its machine said its daemon had just stopped
    /// listening, [`Ended::NotRunning`], at most a keepalive after its
    /// last answer): reached.
    Reached,
    /// It closed refusing this home's key, saying why.
    Refused(String),
    /// It had gone silent first: nothing new (it was told within
    /// [`REACHED_EVERY`] of its last answer).
    Nothing,
}

/// When one connection's machine is told to be still answering.
#[derive(Debug)]
pub struct Reaches {
    every: Duration,
    told: Instant,
}

impl Reaches {
    /// For a connection just reached, and told so: the next is due
    /// `every` on ([`REACHED_EVERY`]).
    pub fn new(every: Duration) -> Reaches {
        Reaches { every, told: Instant::now() }
    }

    /// A look at the connection finds nothing heard for `silent`: whether
    /// to tell, now, that the machine still answers. Only while it answers
    /// (heard within [`not_answering`]), and once each `every`.
    pub fn answering(&mut self, silent: Duration) -> bool {
        self.answering_at(silent, Instant::now())
    }

    /// [`Reaches::answering`], looked at `now`.
    pub fn answering_at(&mut self, silent: Duration, now: Instant) -> bool {
        if silent >= not_answering() || now.saturating_duration_since(self.told) < self.every {
            return false;
        }
        self.told = now;
        true
    }

    /// The connection ended, nothing heard for `silent`, as `ended` says
    /// (if it was said).
    pub fn at_end(silent: Duration, ended: Option<&Ended>) -> AtEnd {
        match ended {
            Some(Ended::Refused(why)) => AtEnd::Refused(why.clone()),
            _ if silent < not_answering() => AtEnd::Reached,
            _ => AtEnd::Nothing,
        }
    }
}

/// For as long as the connection whose path is `path` lasts: each time
/// its machine says nothing listens there any more (ICMP "port
/// unreachable"), find out by dialing it
/// afresh with `dialer` (as `machine` is dialed), and end
/// the connection only if that dial is told the same at every address
/// (it then ended because its daemon isn't running,
/// `Ended::NotRunning`). The machine's word alone ends nothing: anyone
/// can forge it. A fresh dial that gets in is closed again, and one that
/// fails any other way shows nothing: the connection is left to its own
/// timers. The rule the app's clients follow ([`crate::Client`]), for a
/// command line connection of its own (`yori invite --on` holds one for
/// up to an hour), less what only a client that stays can do: one that
/// reaches a daemon started since isn't put in the connection's place,
/// whose idle timeout ends it.
pub async fn end_if_not_listening(path: Path, dialer: yori_net::quic::Dialer, machine: crate::reach::dial::Dialed) {
    loop {
        tokio::select! {
            _ = path.closed() => return,
            _ = path.said_not_listening() => {}
        }
        let fresh = tokio::select! {
            _ = path.closed() => return,
            fresh = machine.dial(&dialer, yori_net::quic::ALPN) => fresh,
        };
        match fresh {
            Err(yori_net::quic::DialError::NotListening(_)) => return path.end_not_running(),
            Ok(spare) => spare.close(),
            Err(_) => {}
        }
    }
}

/// For as long as the connection whose path is `path` lasts, look at
/// whether it hears its machine, as every client does ([`Hearing`]), with
/// nobody to tell: a command line connection whose home can't be found
/// ([`keep_home_told`] looks for the others). The looks are what send a
/// probe while its machine isn't answering, or while its own way looks
/// cut, so that what it sent into an outage is found lost soon after the
/// heal and not at the transport's backed-off loss probe.
pub async fn keep_looking(path: Path) {
    let mut hearing = Hearing::new(path.clone());
    loop {
        tokio::select! {
            _ = tokio::time::sleep(yori_net::quic::hearing_every()) => {}
            _ = hearing.heard_again() => {}
            _ = path.closed() => return,
        }
        hearing.silent_for();
    }
}

/// How long telling the home's daemon may take: kept for next time, so
/// nothing waits long on it.
pub(crate) const TELL_WAIT: Duration = Duration::from_secs(2);

/// For as long as the connection whose path is `path` lasts, tell the
/// daemon of `home` (as client `name`) that the machine with `key` still
/// answers, by [`Reaches`] (each `every`, [`REACHED_EVERY`] but in tests),
/// and as it ends what it ended in: the rule the app's clients follow, for
/// a command line connection of its own (`yori attach --on` goes through
/// [`crate::Client`], which does this itself). Told one at a time, in
/// order; once the daemon says it doesn't keep when a machine was reached,
/// only the end is told (a refusal it keeps). The caller has told it of
/// the reach itself.
pub async fn keep_home_told(home: PathBuf, name: String, key: [u8; 32], path: Path, every: Duration) {
    let socket = home.join("daemon.sock");
    let mut hearing = Hearing::new(path.clone());
    let mut reaches = Reaches::new(every);
    let mut keeps = true;
    loop {
        let ended = tokio::select! {
            _ = tokio::time::sleep(yori_net::quic::hearing_every().min(every)) => None,
            _ = hearing.heard_again() => None,
            ended = path.closed() => Some(ended),
        };
        let silent = hearing.silent_for();
        if let Some(ended) = ended {
            let told = match Reaches::at_end(silent, Some(&ended)) {
                AtEnd::Reached if keeps => Told::Reached(yori_proto::ReachKind::Ended),
                AtEnd::Refused(why) => Told::Refused(why),
                _ => return,
            };
            let _ =
                tokio::time::timeout(TELL_WAIT, crate::v17::home_socket::tell_home_at(&socket, &name, key, told)).await;
            return;
        }
        if keeps && reaches.answering(silent) {
            let told = tokio::time::timeout(
                TELL_WAIT,
                crate::v17::home_socket::tell_home_at(
                    &socket,
                    &name,
                    key,
                    Told::Reached(yori_proto::ReachKind::Answering),
                ),
            )
            .await;
            if let Ok(Ok(said)) = told {
                keeps = said;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_proto::{ClientMsg, Greeting, ReachKind, ServerMsg, Welcome};

    /// What a stand-in home daemon saying `capabilities`, in a scratch
    /// folder, is told when `told` is told to it.
    async fn home_told(capabilities: Vec<String>, told: Told) -> ClientMsg {
        let mut template = *b"/tmp/yori-rk-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        let socket = home.join("daemon.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let serving = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (yori_proto::reader(r), yori_proto::writer(w));
            yori_proto::recv_hello(&mut rd).await.unwrap().unwrap();
            let welcome = Welcome { client_id: 1, role: yori_proto::Role::Owner, capabilities };
            yori_proto::send_greeting(&mut wr, &Greeting::Welcome(welcome)).await.unwrap();
            let (_, msg): (u16, ClientMsg) = yori_proto::recv_on(&mut rd).await.unwrap().unwrap();
            let id = msg.id().unwrap();
            yori_proto::send_on(&mut wr, 0, &ServerMsg::Done { id }).await.unwrap();
            msg
        });
        let kept = crate::v17::home_socket::tell_home_at(&socket, "kai", [7; 32], told).await;
        assert!(kept.is_ok(), "{kept:?}");
        let msg = tokio::time::timeout(Duration::from_secs(10), serving).await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&home);
        msg
    }

    #[tokio::test]
    async fn a_reach_is_told_with_its_kind_to_a_daemon_that_reads_it_and_as_before_to_an_older_one() {
        // A daemon of 29 is told what kind
        // of reach it is, and only one that got in forgets a refusal; one
        // of 28 is told `MachineReached` with no refusal for every kind, as
        // before. A refusal is `MachineReached` to both.
        let now: Vec<String> = yori_proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
        let older: Vec<String> = now.iter().filter(|c| *c != "reach-kind").cloned().collect();
        for kind in [ReachKind::GotIn, ReachKind::Answering, ReachKind::Ended] {
            let to_now = home_told(now.clone(), Told::Reached(kind)).await;
            assert_eq!(to_now, ClientMsg::ReachedMachine { id: 1, key: [7; 32], kind });
            let to_older = home_told(older.clone(), Told::Reached(kind)).await;
            assert_eq!(to_older, ClientMsg::MachineReached { id: 1, key: [7; 32], refused: None });
        }
        for capabilities in [now, older] {
            let refused = home_told(capabilities, Told::Refused("no".into())).await;
            assert_eq!(refused, ClientMsg::MachineReached { id: 1, key: [7; 32], refused: Some("no".into()) });
        }
    }

    #[test]
    fn a_machine_is_told_once_each_minute_while_it_answers_and_at_its_end_as_it_ended() {
        let mut r = Reaches::new(REACHED_EVERY);
        let start = r.told;
        let at = |secs: u64| start + Duration::from_secs(secs);
        let quiet = Duration::from_secs(1);
        // Just reached (told then): not again for a minute.
        assert!(!r.answering_at(quiet, at(0)));
        assert!(!r.answering_at(quiet, at(59)));
        assert!(r.answering_at(quiet, at(60)), "a minute on, answering");
        assert!(!r.answering_at(quiet, at(61)), "once");
        // Silent for 10 s: not answering, so not told, until it is again.
        assert!(!r.answering_at(not_answering(), at(130)));
        assert!(r.answering_at(quiet, at(131)), "heard again");
        assert!(!r.answering_at(quiet, at(190)));
        assert!(r.answering_at(quiet, at(191)));
        // At its end: reached if it answered to it, its refusal if it
        // refused, nothing if it had gone silent.
        assert_eq!(Reaches::at_end(quiet, Some(&Ended::Closed)), AtEnd::Reached);
        assert_eq!(Reaches::at_end(quiet, Some(&Ended::NotRunning)), AtEnd::Reached);
        assert_eq!(Reaches::at_end(quiet, None), AtEnd::Reached);
        assert_eq!(Reaches::at_end(quiet, Some(&Ended::Refused("no".into()))), AtEnd::Refused("no".into()));
        assert_eq!(Reaches::at_end(not_answering(), Some(&Ended::Refused("no".into()))), AtEnd::Refused("no".into()));
        assert_eq!(Reaches::at_end(not_answering() * 3, Some(&Ended::TimedOut)), AtEnd::Nothing);
    }
}
