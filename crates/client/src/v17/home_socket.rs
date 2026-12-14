//! This home's own daemon, asked on a connection of its own that ends
//! here: never one that starts the daemon, nor the one a client keeps.
//! What a client of another machine tells its home of that machine
//! ([`tell_home_at`]), and how its home lists that machine now
//! ([`listed_at`]), read again before every dial after a client's first
//! ([`Core::list_again`]); and the machines a session's chat reads from
//! it, as it keeps them now ([`Core::machines_dialed_now`]).

#[cfg(unix)]
use super::greeting::{self, Opened};
#[cfg(unix)]
use super::speech::{Read, Speech};
use super::{Core, Remote};
#[cfg(unix)]
use super::{Rd, Wr};
use crate::Error;
use yori_net::PublicKey;
use yori_proto::MachineInfo;
use yori_proto::relay::NoRelay;
#[cfg(unix)]
use yori_proto::{self as proto, ClientMsg, Greeting, ServerMsg};

/// The id of the one request each connection here asks (as
/// [`crate::reach::Told::ask`] makes its requests too).
#[cfg(unix)]
const ASKED: u64 = 1;

/// Another machine as this home's daemon lists it, for dialing it.
pub(super) struct Listed {
    pub(super) reach: yori_relay_client::Dialed,
    /// Its home relay, or why it has none, as it last told this home;
    /// `None` while it told nothing.
    pub(super) home_relay: Option<Result<String, NoRelay>>,
    /// Who let this home in there, as this home's daemon keeps them with
    /// the machine's record (the letter): what a session's chat
    /// there joins by itself from.
    pub(super) letters: Vec<crate::Letter>,
}

impl Listed {
    pub(super) fn of(machine: &MachineInfo) -> Result<Listed, Error> {
        let reach = yori_relay_client::Dialed::of(machine).map_err(|e| Error::NoDaemon(format!("{e:#}")))?;
        let home_relay =
            machine.relay.as_ref().map(|told| told.as_ref().map(|listed| listed.relay.clone()).map_err(|why| *why));
        Ok(Listed { reach, home_relay, letters: machine.let_in.clone() })
    }
}

impl Core {
    /// Read again how this home lists `remote` before dialing it again,
    /// so what changed there since (its relay turned on or off, the
    /// machine at another relay, other addresses) is how it is dialed
    /// from now on. It is dialed as it was last listed
    /// when the home can't say now: its daemon doesn't answer (it is
    /// restarting), no longer lists the machine, or lists a relay this
    /// client can't read; what it last could read still says where the
    /// machine was.
    pub(super) async fn list_again(&self, remote: &Remote) {
        let machine = match &self.local_home {
            Some(home) => home.machine_info_of(&remote.key),
            None => listed_at(&self.daemon.socket(), &self.name, &remote.key).await.ok().flatten(),
        };
        let Some(machine) = machine else { return };
        if let Ok(listed) = Listed::of(&machine) {
            *remote.listed.lock().unwrap() = listed;
        }
    }

    /// The machines this home's daemon dials, as it says now: each one's device
    /// key, and how long ago a client of this home last reached it, when it
    /// keeps that. Asked each time, never kept from before; `None` when it
    /// can't be asked, or doesn't answer.
    pub(crate) async fn machines_dialed_now(&self) -> Option<Vec<MachineInfo>> {
        if let Some(home) = &self.local_home {
            return Some(home.machines_info());
        }
        #[cfg(unix)]
        {
            let mut home = greeted(&self.daemon.socket(), &self.name).await.ok()?;
            match home.answer(&ClientMsg::Machines { id: ASKED }).await.ok()? {
                ServerMsg::Machines { machines, .. } => Some(machines),
                _ => None,
            }
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// Tell the daemon at `socket` (as client `name`) what `told` says of the
/// machine with `key`: it refused this home's key (`MachineReached` with
/// the refusal), a reach of the kind it is (`ReachedMachine`), or of its
/// relay.
pub(crate) async fn tell_home_at(
    socket: &std::path::Path,
    name: &str,
    key: [u8; 32],
    told: crate::reach::Told,
) -> Result<(), Error> {
    #[cfg(unix)]
    {
        let mut home = greeted(socket, name).await?;
        let ask = told.ask(key)?;
        home.answer(&ask).await.map(drop)
    }
    #[cfg(not(unix))]
    {
        let _ = (socket, name, key, told);
        Err(Error::NoDaemon("this system runs no local daemon".into()))
    }
}

/// How the daemon at `socket` (asked as client `name`) lists the machine
/// with `key` now: `None` when it dials no such machine.
pub(super) async fn listed_at(
    socket: &std::path::Path,
    name: &str,
    key: &PublicKey,
) -> Result<Option<MachineInfo>, Error> {
    #[cfg(unix)]
    {
        let mut home = greeted(socket, name).await?;
        match home.answer(&ClientMsg::Machines { id: ASKED }).await? {
            ServerMsg::Machines { machines, .. } => Ok(machines.into_iter().find(|m| m.key == *key.as_bytes())),
            other => Err(Error::NotAnswered(format!("this home's daemon answered {other:?} for its machines"))),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (socket, name, key);
        Err(Error::NoDaemon("this system runs no local daemon".into()))
    }
}

/// A connection to this home's daemon, said hello on: its two ends, and
/// how it is spoken.
#[cfg(unix)]
struct Home {
    rd: proto::Reader<Rd>,
    wr: proto::Writer<Wr>,
    speech: Speech,
}

/// A connection to the daemon at `socket`, its major settled as every
/// client's is, said hello on as client `name`.
#[cfg(unix)]
async fn greeted(socket: &std::path::Path, name: &str) -> Result<Home, Error> {
    let stream = tokio::net::UnixStream::connect(socket).await.map_err(|e| Error::NoDaemon(format!("{e:#}")))?;
    let Opened { halves: (r, w), major } = greeting::opened_here(stream, socket).await?;
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    greeting::send_hello(&mut wr, major, name).await.map_err(lost)?;
    match greeting::recv_greeting(&mut rd, major).await {
        Ok(Some(greeted)) => match greeted.greeting {
            Greeting::Welcome(_) => Ok(Home { rd, wr, speech: greeting::speech_of(major) }),
            Greeting::Refused(why) => Err(Error::NoDaemon(why)),
        },
        Ok(None) | Err(_) => Err(Error::Disconnected),
    }
}

#[cfg(unix)]
impl Home {
    /// Send `ask`, request [`ASKED`], and read until it is answered: its
    /// answer, its refusal in the daemon's words, or why it was left not
    /// answered.
    async fn answer(&mut self, ask: &ClientMsg) -> Result<ServerMsg, Error> {
        proto::send_frame(&mut self.wr, self.speech.frame(0, ask)?).await.map_err(lost)?;
        loop {
            let Some(frame) = proto::recv_frame(&mut self.rd).await.map_err(lost)? else {
                return Err(Error::Disconnected);
            };
            match self.speech.read(&frame) {
                Read::Message(_, m) => match *m {
                    ServerMsg::Error { id: Some(ASKED), message } => return Err(Error::Refused(message)),
                    m if m.id() == Some(ASKED) => return Ok(m),
                    _ => {}
                },
                Read::NotAnswered { id: ASKED, why, .. } => return Err(Error::NotAnswered(why)),
                _ => {}
            }
        }
    }
}

#[cfg(unix)]
fn lost(e: impl std::fmt::Display) -> Error {
    Error::NoDaemon(e.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;
    use yori_proto::{Role, Welcome};

    /// A stand-in home daemon of protocol 37, in a scratch folder: it
    /// closes a connection that begins with a preamble, as every daemon
    /// of 0.1.1 or older does, says what such a daemon can (no `"relay"`,
    /// no `"chat"`) on the next, and answers `Machines` with `machines`.
    async fn a_home_of_37(machines: Vec<MachineInfo>) -> (PathBuf, tokio::task::JoinHandle<()>) {
        let mut template = *b"/tmp/yori-hs-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        let listener = tokio::net::UnixListener::bind(home.join("daemon.sock")).unwrap();
        let older = |c: &&&str| !["relay", "chat"].contains(*c);
        let capabilities: Vec<String> = proto::CAPABILITIES.iter().filter(older).map(|c| c.to_string()).collect();
        let serving = tokio::spawn(async move {
            drop(listener.accept().await.unwrap());
            let (stream, _) = listener.accept().await.unwrap();
            let (r, w) = stream.into_split();
            let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
            proto::recv_hello(&mut rd).await.unwrap().unwrap();
            let welcome = Welcome { client_id: 1, role: Role::Owner, capabilities };
            proto::send_greeting(&mut wr, &Greeting::Welcome(welcome)).await.unwrap();
            let frame = proto::recv_frame(&mut rd).await.unwrap().unwrap();
            let (_, asked) = proto::decode_on::<ClientMsg>(&frame).unwrap();
            let id = asked.id().unwrap();
            let answer = ServerMsg::Machines { id, machines };
            let bytes = proto::encode_on(0, &answer).unwrap();
            proto::send_frame(&mut wr, bytes.into()).await.unwrap();
        });
        (home, serving)
    }

    #[tokio::test]
    async fn a_home_daemon_of_an_older_version_is_read_in_its_own_shape() {
        // #240: every field after a hello was read at this client's own
        // version, so a home daemon of 37 had its `Machines` misread.
        let studio = crate::reach::tests::listed();
        let key = PublicKey::from_bytes(studio.key).unwrap();
        let (home, serving) = a_home_of_37(vec![studio.clone()]).await;
        let socket = home.join("daemon.sock");
        let listed = tokio::time::timeout(Duration::from_secs(10), listed_at(&socket, "kai", &key));
        let listed = listed.await.expect("never answered");
        serving.await.unwrap();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(listed.unwrap(), Some(studio));
    }
}
