//! Taking connections: this machine's socket (and which terminal a local
//! caller runs in), any transport with its grant, and a network peer
//! admitted by the trust store.

use crate::connection::{Greeted, Wire};
use crate::grant::{Admission, Grant, MadeFrom, Peer, RecordedStarter, Starter};
use crate::log::log;
use crate::opening::{self, Opened, Settling};
use crate::served::{CutOff, Served};
use crate::speech::LEGACY_RELEASE;
use crate::starts_in_flight::{StillStarting, TokenOwner};
use crate::terminal::Terminal;
use crate::{Daemon, flush_wait, hello_wait, holder, identity, session};
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use yori_net::PublicKey;
use yori_proto::PROTOCOL_VERSION;

impl Daemon {
    /// Make this machine's private socket (mode 0600). Separate from
    /// [`Daemon::serve_unix`] so the caller can say it's listening only
    /// once it is.
    #[cfg(unix)]
    pub fn bind_unix(path: &std::path::Path) -> Result<tokio::net::UnixListener> {
        use std::os::unix::fs::PermissionsExt as _;
        let listener =
            tokio::net::UnixListener::bind(path).with_context(|| format!("opening the socket {}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(listener)
    }

    /// Accept connections on a socket from [`Daemon::bind_unix`]. Anyone who
    /// can open the socket is this machine's user, so each is granted Owner
    /// of this machine: keep the socket private.
    #[cfg(unix)]
    pub async fn serve_unix(self: Arc<Self>, listener: tokio::net::UnixListener) -> Result<()> {
        let mut accepting = self.handover.accepting.subscribe();
        loop {
            // Not while handing over in place: those who connect wait in
            // the backlog for whichever image takes them.
            if accepting.wait_for(|a| *a).await.is_err() {
                return Ok(());
            }
            // Stopping first: it is set before the handover is answered,
            // so whoever connects after the answer is never taken here.
            let (stream, _) = tokio::select! {
                biased;
                _ = accepting.wait_for(|a| !*a) => continue,
                taken = listener.accept() => taken?,
            };
            let (daemon, log) = (self.clone(), self.config.log.clone());
            tokio::spawn(async move {
                if let Err(e) = daemon.serve_local(stream).await {
                    log!(log, "yori: connection ended: {e:#}");
                }
            });
        }
    }

    /// Serve one connection on this machine's own socket.
    /// Anyone who can open it is this machine's user, so a connection from
    /// outside every terminal is Owner of the machine, as ever. One from a
    /// process in a terminal here (the connecting process, from the
    /// socket's peer credentials, carries that terminal's token in its
    /// environment) acts as that terminal's starter: their person and the
    /// grant the trust store gives their key now, never more than the
    /// socket's. What the client says is never asked.
    #[cfg(unix)]
    pub async fn serve_local(self: Arc<Self>, stream: tokio::net::UnixStream) -> Result<()> {
        let pid = holder::peer_pid(&stream);
        let caller = match pid {
            Some(pid) => self.caller_of(pid).await,
            None => Caller::Outside,
        };
        let (r, w) = stream.into_split();
        let admission = match caller {
            Caller::Outside => Admission::local(Grant::Machine),
            Caller::In { terminal, admission } => Admission { caller: MadeFrom::Terminal(terminal), ..admission },
            Caller::Refused { why } => {
                // Refused at its hello, in its major, before anything is
                // served.
                if let Some(mut opened) = opening::open(r, w, Settling::ByPreamble).await? {
                    let _ = opened.refuse(&why).await;
                }
                bail!(why);
            }
        };
        self.serve_admitted(r, w, admission).await
    }

    /// Which terminal process `pid` runs in, by the token in its
    /// environment, and whose authority a call from it has: that
    /// terminal's starter's, as its record keeps it, whether the terminal
    /// is listed or not (being started, given up, being ended, or ended:
    /// [`Daemon::owner_of_token`]). A token this home's daemon made that
    /// names no terminal it knows (one that ended before the newest 4,096
    /// ended terminals did, or one whose holder isn't
    /// answering yet with its record lost) is refused, never taken for one
    /// from outside. A malformed or foreign token gives no live caller
    /// and cannot request app actions. Otherwise the process keeps local
    /// access unless its Unix session belongs to an unknown program
    /// ([`Daemon::in_unknown_program`]). One whose terminal is still
    /// starting once the wait for it is up is refused.
    async fn caller_of(&self, pid: u32) -> Caller {
        let token = tokio::task::spawn_blocking(move || holder::sweep::peer_token(pid)).await.ok().flatten();
        let valid = token.as_ref().and_then(|t| t.as_ref().ok());
        let owner = match valid {
            Some(token) => self.owner_of_token(token).await,
            None => Ok(None),
        };
        match owner {
            Ok(Some(owner)) => self.caller_as(owner),
            Ok(None) if valid.is_some_and(|t| self.token_key.made(t)) => {
                Caller::Refused { why: UNKNOWN_TERMINAL.into() }
            }
            Ok(None) if self.in_unknown_program(pid).await => Caller::unknown_starter(None),
            Ok(None) if token.is_some() => Caller::In { terminal: None, admission: Admission::local(Grant::Machine) },
            Ok(None) => Caller::Outside,
            Err(StillStarting { address }) => Caller::Refused {
                why: format!("{address}, the terminal this runs in, is still starting; try again in a moment"),
            },
        }
    }

    /// A call from inside the terminal `owner` names, with the authority
    /// of its starter as `owner` keeps it: refused when nobody can be
    /// known, or the starter has no access now.
    fn caller_as(&self, owner: TokenOwner) -> Caller {
        let terminal = owner.terminal.and_then(|id| self.terminal_by_id(id));
        let address = terminal.as_ref().map(|t| t.address());
        let shown = address.clone().unwrap_or_else(|| "a terminal that has gone".to_string());
        let terminal = terminal.map(|t| t.id());
        let in_it = |grant, peer, name, by_trust| Caller::In {
            terminal,
            admission: Admission { grant, peer, name, by_trust, path: None, caller: MadeFrom::Outside },
        };
        match owner.starter {
            // Started on this machine's own socket (or by a build before
            // M4, which only had it): Owner of the machine.
            RecordedStarter::Unnamed | RecordedStarter::Named(Starter::ThisMachine) => {
                in_it(Grant::Machine, Peer::ThisMachine, None, false)
            }
            RecordedStarter::Unknown => Caller::unknown_starter(address.as_deref()),
            RecordedStarter::Named(Starter::Key(bytes)) => {
                let Ok(key) = PublicKey::from_bytes(bytes) else {
                    return Caller::no_longer_allowed(&shown);
                };
                let peer = Peer::Key { key, network: false };
                // What the trust store gives the key now (read again, under
                // its lock, as the connection is registered for its changes).
                if let Ok(trusted) = self.identity.admit(&key) {
                    let grant = if trusted.owner { Grant::Machine } else { Grant::sessions(trusted.sessions) };
                    return in_it(grant, peer, Some(trusted.name), true);
                }
                let keyed = self.trust.keyed.lock().unwrap().get(&bytes).cloned();
                match keyed {
                    Some(grant) => in_it(grant, peer, None, false),
                    None => Caller::no_longer_allowed(&shown),
                }
            }
        }
    }

    /// The listed terminal with id `id`.
    pub(crate) fn terminal_by_id(&self, id: u64) -> Option<Arc<Terminal>> {
        self.sessions.lock().unwrap().terminals().into_iter().find(|t| t.id() == id)
    }

    /// Serve one connection, over any transport, with what the transport
    /// granted it: every request is decided by `grant`. Owner of the machine
    /// is this machine's own socket; a grant of some sessions with no key
    /// (tests) is given a key of its own, for this connection only, so
    /// nothing else counts as it. [`Daemon::serve_admitted`] takes who it
    /// is too.
    pub async fn serve<R, W>(self: Arc<Self>, r: R, w: W, grant: Grant) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let admission = match grant {
            Grant::Machine => Admission::local(Grant::Machine),
            sessions => Admission::with_key(sessions, yori_net::DeviceKey::generate()?.public()),
        };
        self.serve_admitted(r, w, admission).await
    }

    /// What this machine's trust store lets `key` do, for a transport that
    /// proved the peer holds it: a device, Owner of this
    /// machine; a member, a role in each of its sessions; anyone else is
    /// refused, saying why, before anything is served. So is everyone while
    /// networking is off (its key can't be read, or the store is left
    /// alone). The name it is known by is its trust entry's.
    pub fn admit(&self, key: &PublicKey) -> Result<Admission> {
        let trusted = self.identity.admit(key)?;
        let grant = if trusted.owner { Grant::Machine } else { Grant::sessions(trusted.sessions.clone()) };
        if trusted.owner {
            self.note_seen(*key);
        }
        Ok(Admission {
            grant,
            peer: Peer::Key { key: *key, network: true },
            name: Some(trusted.name),
            by_trust: true,
            path: None,
            caller: MadeFrom::Outside,
        })
    }

    /// A device connected: when it was last seen is written down in the
    /// background, after any change to the store in progress.
    fn note_seen(&self, key: PublicKey) {
        let (Some(me), Ok(runtime)) = (self.me.upgrade(), tokio::runtime::Handle::try_current()) else { return };
        runtime.spawn(async move {
            let _one = me.trust.changing.lock().await;
            let identity = me.identity.clone();
            let now = identity::now();
            let written = tokio::task::spawn_blocking(move || {
                identity.change(|t| {
                    t.seen(&key, now);
                    Ok(())
                })
            })
            .await;
            if let Ok(Err(e)) = written {
                log!(me.config.log, "yori: couldn't note when {} was last seen: {e:#}", key.fingerprint().short());
            }
            for note in me.identity.notes() {
                log!(me.config.log, "yori: {note}");
            }
        });
    }

    /// Serve one connection as `admission` says: with its grant, as who it
    /// is, its major settled by its first bytes (a preamble, or a legacy
    /// hello).
    pub async fn serve_admitted<R, W>(self: Arc<Self>, r: R, w: W, admission: Admission) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        self.serve_to_its_end(r, w, admission, Settling::ByPreamble).await?.ended
    }

    /// [`Daemon::serve_admitted`], its major settled as `settling` says,
    /// saying how its serving ended: an error if it never was (no hello,
    /// or refused at it).
    pub(crate) async fn serve_to_its_end<R, W>(
        self: Arc<Self>,
        r: R,
        w: W,
        admission: Admission,
        settling: Settling,
    ) -> Result<Served<R>>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let Admission { grant, peer, name: trusted_name, by_trust, path, caller } = admission;
        self.keep_chosen_grant(by_trust, peer, &grant);
        // A peer over the network says hello within a bound, or is hung up on.
        let opened = match peer.is_network() {
            true => match tokio::time::timeout(hello_wait(), opening::open(r, w, settling)).await {
                Ok(opened) => opened?,
                Err(_) => bail!("no hello within {} s", hello_wait().as_secs()),
            },
            false => opening::open(r, w, settling).await?,
        };
        let Some(mut opened) = opened else { return Ok(Served { ended: Ok(()), cut_off: None, reader: None }) };
        // A name from the trust store wins over the one a peer says:
        // Hello's is a label for the local socket only. Roles come from the
        // transport whatever the hello says.
        let name = trusted_name.unwrap_or_else(|| opened.name().to_string());
        let admitted = match self.legacy_refused(&opened) {
            Some(why) => Err(why),
            None => self.admit_again(by_trust, peer, grant, name).await,
        };
        let (grant, name, registering) = match admitted {
            Ok(admitted) => admitted,
            Err(why) => {
                let refusing = opened.refuse(&why);
                let sent = tokio::time::timeout(flush_wait(), refusing).await.is_ok_and(|s| s.is_ok());
                let cut_off = path.as_ref().map(|_| CutOff::new(&self, why.clone(), sent));
                let reader = Some(opened.into_reader());
                return Ok(Served { ended: Err(anyhow::anyhow!(why)), cut_off, reader });
            }
        };
        let id = self.new_member_id();
        let (rd, wr, speech, capabilities) = opened.into_parts();
        let greeted = Greeted { id, name, capabilities, grant, peer, path, caller };
        let served = self.clone().serve_as(Wire { rd, wr, speech }, greeted, registering).await;
        self.trust.member_ids.lock().unwrap().remove(&id);
        Ok(served)
    }

    /// A key a transport in this process chose (the harness): a call from
    /// a terminal it starts acts with its grant.
    fn keep_chosen_grant(&self, by_trust: bool, peer: Peer, grant: &Grant) {
        let (false, Peer::Key { key, network: false }) = (by_trust, peer) else { return };
        {
            let mut keyed = self.trust.keyed.lock().unwrap();
            if keyed.len() < MAX_KEYED || keyed.contains_key(key.as_bytes()) {
                keyed.insert(*key.as_bytes(), grant.clone());
            }
        }
        // A person with a role in sessions: those are shared.
        self.reshare();
    }

    /// Let in by the trust store: what it gives the key is read again now,
    /// under the lock every change to it takes, and the connection is
    /// registered for those changes before that lock goes (the guard
    /// returned), so a change made since `admit` (the key removed, a
    /// session taken) is never missed. Refused, why.
    async fn admit_again(
        &self,
        by_trust: bool,
        peer: Peer,
        grant: Grant,
        name: String,
    ) -> std::result::Result<(Grant, String, Option<tokio::sync::MutexGuard<'_, ()>>), String> {
        let (true, Peer::Key { key, .. }) = (by_trust, peer) else { return Ok((grant, name, None)) };
        let guard = self.trust.changing.lock().await;
        match self.identity.admit(&key) {
            Ok(t) => {
                let grant = if t.owner { Grant::Machine } else { Grant::sessions(t.sessions) };
                Ok((grant, t.name, Some(guard)))
            }
            // Never written to a peer under the trust store's lock: one
            // that doesn't read would hold every change up.
            Err(e) => Err(format!("{e:#}")),
        }
    }

    /// Why a legacy hello is refused, if it is: legacy is 0.1.1's protocol
    /// at its version alone, and a client older than that has none of the
    /// paths it would need here.
    fn legacy_refused<R, W>(&self, opened: &Opened<R, W>) -> Option<String> {
        let Opened::Legacy { hello, .. } = opened else { return None };
        (hello.version != PROTOCOL_VERSION).then(|| {
            let release = self.build_said().release;
            format!(
                "this machine runs Yori {release}, which speaks to {LEGACY_RELEASE} and later: update the Yori connecting to it"
            )
        })
    }

    /// A member id no open connection has: random, never 0.
    fn new_member_id(&self) -> u64 {
        let mut ids = self.trust.member_ids.lock().unwrap();
        loop {
            let id = session::random_id();
            if id != 0 && ids.insert(id) {
                return id;
            }
        }
    }
}

/// The most keys [`Daemon`] keeps the grants of when a transport in this
/// process chose them (the harness): far more than any run has people.
const MAX_KEYED: usize = 4096;

/// Why a call carrying a token this daemon made, that names no terminal it
/// knows, is refused.
const UNKNOWN_TERMINAL: &str = "the terminal this runs in has ended, or can't be reached yet, so a call from \
                                inside it is refused; run it from a terminal that's running";

/// Where a connection on this machine's socket comes from.
enum Caller {
    /// Outside every terminal of this daemon: this machine's user.
    Outside,
    /// In `terminal` (`None`: one removed since its program ended), acting
    /// as its starter as `admission` says.
    In { terminal: Option<u64>, admission: Admission },
    /// Refused at its greeting, saying `why`: its terminal's starter has no
    /// access here now or isn't known, its token names a terminal this
    /// daemon no longer knows, or its terminal is still starting.
    Refused { why: String },
}

impl Caller {
    /// In the terminal at `terminal`, whose starter has no access here any
    /// more.
    fn no_longer_allowed(terminal: &str) -> Caller {
        Caller::Refused { why: format!("{terminal} was started by someone who has no access to this machine now") }
    }

    /// Refused: nothing says who started the terminal the call comes from
    /// (named by its `address`, when it is still listed).
    fn unknown_starter(address: Option<&str>) -> Caller {
        let terminal =
            address.map_or("the terminal this runs in".into(), |a| format!("{a}, the terminal this runs in"));
        let why = format!(
            "nothing says who started {terminal}, so a call from inside it is refused; run it from another terminal"
        );
        Caller::Refused { why }
    }
}
