//! Dialing another machine with this home's key and saying hello there,
//! and telling this home's daemon what that ended in.

use super::OPEN;
use crate::Conn;
use anyhow::{Context as _, Result, bail};
use std::time::Duration;
use yori_client::Dials;
use yori_client::reach::dial::Dialed;
use yori_net::quic::{ALPN, Connection, Dialer, Ended, Timers};
use yori_proto::{ClientMsg, MachineInfo};

/// Dial `m` with this home's key and say hello there. A refusal is kept
/// by this home's daemon (`told`), and so is getting in, which it keeps as
/// when `m` was last reached too; a
/// machine that refused this home before and doesn't answer now is said to
/// have refused it, as it did.
pub(super) async fn dial(m: &MachineInfo, timers: Timers, dials: &Dials) -> Result<Conn> {
    match dial_speaking(m, timers, yori_proto::PROTOCOL_VERSION, dials).await {
        Ok(conn) => Ok(conn),
        // A daemon from before daemons let in any protocol version refuses
        // this version, saying the one it speaks: dialed again, saying that.
        Err(e) => match crate::speaks(&e).filter(|v| *v != yori_proto::PROTOCOL_VERSION) {
            Some(v) => dial_speaking(m, timers, v, dials).await.map_err(|_| e),
            None => Err(e),
        },
    }
}

/// [`dial`], saying hello in `version`.
async fn dial_speaking(m: &MachineInfo, timers: Timers, version: u32, dials: &Dials) -> Result<Conn> {
    let dialer = dialer(timers, dials)?;
    let dialed = Dialed::of(m)?;
    let link = reach(m, &dialer, &dialed).await?;
    let (send, recv) = match link.open_stream().await {
        Ok(s) => s,
        Err(e) => match tokio::time::timeout(Duration::from_secs(1), link.closed()).await {
            Ok(Ended::Refused(why)) => bail!("{}", refused_now(m, &why).await),
            Ok(Ended::Busy(why)) => bail!("{} can't take this connection now: {why}", m.name),
            _ => bail!("{}: {e:#}", m.name),
        },
    };
    match crate::hello_over_as(Box::new(recv), Box::new(send), version).await {
        Ok(conn) => Ok(welcomed(conn, m, link, dialer, dialed).await),
        // Refused before anything was read: the reason came with the close.
        Err(e) => match tokio::time::timeout(Duration::from_secs(1), link.closed()).await {
            Ok(Ended::Refused(why)) => bail!("{}", refused_now(m, &why).await),
            Ok(Ended::Busy(why)) => bail!("{} can't take this connection now: {why}", m.name),
            _ => Err(e.context(format!("saying hello to {}", m.name))),
        },
    }
}

/// The link to `m`, dialed: a machine that refused this home before and
/// doesn't answer now is said to have refused it, as it did.
async fn reach(m: &MachineInfo, dialer: &Dialer, dialed: &Dialed) -> Result<Connection> {
    let link = match dialed.dial(dialer, ALPN).await {
        Ok(link) => link,
        Err(e) => match &m.refused {
            Some(r) => bail!("{}", refused_before(m, &r.why)),
            None => return Err(e.into()),
        },
    };
    Ok(link)
}

/// `m` let this home in on `conn`, over `link`: kept open, and this home's
/// daemon told so, and how the link does for as long as it lasts.
async fn welcomed(mut conn: Conn, m: &MachineInfo, link: Connection, dialer: Dialer, dialed: Dialed) -> Conn {
    told(m, None).await;
    // For as long as it lasts (`yori invite --on` waits on joins for
    // up to an hour), this home's daemon is told it still answers,
    // once a minute, by the client crate's rule, and what it ended in.
    // And if its machine says nothing listens there any more, that
    // is found out by dialing it afresh, and the connection ended
    // if it is so: a command that
    // waits isn't left to the idle timeout by a daemon that died.
    let listening = yori_client::reach::end_if_not_listening(link.path(), dialer, dialed);
    if let Ok(home) = crate::home::dir() {
        let told = yori_client::reach::keep_home_told(
            home,
            crate::user_name(),
            m.key,
            link.path(),
            yori_client::reach::REACHED_EVERY,
        );
        conn.telling = Some(tokio::spawn(async move {
            tokio::join!(told, listening);
        }));
    } else {
        // No home to tell: looked at all the same, as every
        // connection is (the looks send its probes).
        let looking = yori_client::reach::keep_looking(link.path());
        conn.telling = Some(tokio::spawn(async move {
            tokio::join!(looking, listening);
        }));
    }
    OPEN.lock().unwrap().push(link.closer());
    conn.link = Some(Box::new(link));
    conn.on = Some(m.name.clone());
    conn
}

/// How long telling this home's daemon what a machine said may take: it
/// is kept for next time, so a command never waits long on it.
const TELL_WAIT: Duration = Duration::from_secs(2);

/// Tell this home's daemon what dialing `m` ended in: it refused this home's
/// key saying `refused`, or (`None`) it let this home in, which a daemon of
/// protocol 28 keeps as when it was last reached. Kept with
/// the machine, so every client of this home says so and none dials it in
/// vain; best effort, as the command goes on either way.
async fn told(m: &MachineInfo, refused: Option<&str>) {
    let tell = async {
        let mut here = crate::connect().await?;
        let tell = telling(&here, m.key, refused.map(str::to_string));
        here.request(tell).await
    };
    let _ = tokio::time::timeout(TELL_WAIT, tell).await;
}

/// What tells `here`, this home's daemon, what dialing the machine with
/// `key` ended in just now: its refusal (`MachineReached`), or that this
/// home got in (`ReachedMachine` with [`yori_proto::ReachKind::GotIn`] to a
/// daemon that says `"reach-kind"`, which forgets a refusal only for that
/// kind; `MachineReached` with no refusal to an older one, as before).
pub(super) fn telling(here: &Conn, key: [u8; 32], refused: Option<String>) -> impl FnOnce(u64) -> ClientMsg + use<> {
    let kinds = here.capabilities.iter().any(|c| c == "reach-kind");
    move |id| match refused {
        None if kinds => ClientMsg::ReachedMachine { id, key, kind: yori_proto::ReachKind::GotIn },
        refused => ClientMsg::MachineReached { id, key, refused },
    }
}

/// `m` refused this home's key just now, saying `why`: kept, and said.
async fn refused_now(m: &MachineInfo, why: &str) -> String {
    told(m, Some(why)).await;
    format!("{} refused this machine: {why}", m.name)
}

/// `m` refused this home's key when it was last reached, saying `why`,
/// and doesn't answer now: what it said is what is known.
pub(super) fn refused_before(m: &MachineInfo, why: &str) -> String {
    format!("{} refused this machine when it was last reached: {why}", m.name)
}

/// A dialer with this home's key, which its daemon made, saying and hearing
/// what `dials` give.
pub(crate) fn dialer(timers: Timers, dials: &Dials) -> Result<Dialer> {
    let home = crate::home::dir()?;
    let key = yori_net::key::load(&home).context("dialing another machine needs this home's key")?;
    Ok(dials.dialer(key, timers))
}
