//! `yori join`: joining a session with the key code
//! someone gave. `yori join <code> --at <address>` dials that machine,
//! proves the code, shows six digits to compare with the inviter's
//! screen, records the machine in this home once let in, and attaches to
//! the session. `--at` takes a `y1:` address too, which reaches the
//! machine through its relay; without `--at`, the machine
//! is found on the LAN by the code's tag, which a machine announces while
//! someone waits on that invite.

use crate::Conn;
use crate::invite::{a_role, shown_code};
use crate::machines::Target;
use anyhow::{Context as _, Result, bail};
use std::time::Duration;
use yori_client::reach::joining::JoinAt;
use yori_client::{Client, Feature};
use yori_net::code::KeyCode;
use yori_net::join::{Joined, Joining};
use yori_net::quic::{Dialer, Timers};
use yori_net::tls::Expect;
use yori_net::trust::TrustRole;
use yori_proto::{ClientMsg, MachineInfo, Role, ServerMsg};

/// The longest `yori join` without `--at` spends trying the machines nearby
/// that announce the key code's tag, one after another.
const TRYING_NEARBY: Duration = Duration::from_secs(120);

/// Somewhere the inviting machine may be.
struct Candidate {
    /// As it is named while it is tried.
    shown: String,
    at: JoinAt,
}

/// `yori join <code> [--at <address>]`: join the session the key code was
/// made for, comparing codes with the person who invited, then attach.
pub async fn join(
    code: String,
    at: Option<String>,
    name: Option<String>,
    dials: &yori_client::Dials,
    saying: &crate::saying::Saying,
) -> Result<()> {
    let code = KeyCode::parse(&code)?;
    // This home's daemon (started if needed: it makes the key this dials with).
    let mut here = crate::connect().await?;
    let home = crate::attach::client_of(&Target::Here, dials).await?;
    let candidates = candidates(&mut here, at.as_deref(), code.tag()).await?;
    home_records_relays(&home, &candidates)?;
    let name = offered_name(&mut here, name).await?;
    let dialer = crate::machines::dialer(Timers::default(), dials)?;
    let (joining, reached) = reach(&dialer, &candidates, &code, &name).await?;
    drop(code);
    // Where it is recorded: what was typed, else where it answered.
    let at = at.or_else(|| joining.address());
    let joined = compare(joining, reached).await?;
    let machine = record(&mut here, &home, &joined, at).await?;
    let (session, role, on) = (&joined.session_name, a_role(role_of(joined.role)), &machine.name);
    println!("joined {session} on {on} as {role}: `yori ls --on {on}` lists it");
    attach(machine, &joined, dials, saying).await
}

/// Where to try: the address typed, or each machine nearby announcing
/// the code's tag.
async fn candidates(here: &mut Conn, at: Option<&str>, tag: u16) -> Result<Vec<Candidate>> {
    match at {
        Some(at) => Ok(vec![Candidate { shown: at.to_string(), at: JoinAt::typed(at)? }]),
        None => nearby_with(here, tag).await,
    }
}

/// Refused before anything is dialed when a candidate is reached through
/// a relay and this home's daemon couldn't record a machine reached so
/// (one from before relays).
fn home_records_relays(home: &Client, candidates: &[Candidate]) -> Result<()> {
    if candidates.iter().any(|c| matches!(c.at, JoinAt::Relay(_))) && !home.can(Feature::Relays) {
        bail!(
            "this machine's daemon runs a Yori from before relays, so it can't record a machine joined at a `y1:` \
             address: restart it on this build (`yori restart`)"
        );
    }
    Ok(())
}

/// The name the joiner is shown by there: `name`, or this machine's.
async fn offered_name(here: &mut Conn, name: Option<String>) -> Result<String> {
    if let Some(name) = name {
        return Ok(name);
    }
    match here.request(|id| ClientMsg::Key { id, new: false }).await? {
        ServerMsg::Key { key, .. } => Ok(key.name),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// A role a machine recorded, as the protocol says it.
fn role_of(role: TrustRole) -> Role {
    match role {
        TrustRole::Viewer => Role::Viewer,
        TrustRole::Editor => Role::Editor,
    }
}

/// Try each candidate in turn until one takes the code: its connection,
/// and which it was. One answering with a wrong-code refusal isn't the one
/// that invited you: the next is tried, for at most [`TRYING_NEARBY`] in
/// all (many slow announcers could otherwise take many minutes).
async fn reach<'c>(
    dialer: &Dialer,
    candidates: &'c [Candidate],
    code: &KeyCode,
    name: &str,
) -> Result<(Joining, &'c Candidate)> {
    let until = tokio::time::Instant::now() + TRYING_NEARBY;
    for candidate in candidates {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        let Ok(attempt) = tokio::time::timeout(left, candidate.at.begin(dialer, code, name)).await else {
            bail!(
                "no machine nearby announcing this key code let you in within {} minutes: ask whoever invited you \
                 for their machine's address and run `yori join <key code> --at <address>`",
                TRYING_NEARBY.as_secs() / 60
            )
        };
        match attempt {
            Ok(joining) => return Ok((joining, candidate)),
            Err(e) if candidates.len() > 1 && e.to_string() == yori_net::join::WRONG_CODE => {
                println!("{} doesn't have that key code: trying the next", candidate.shown);
            }
            Err(e) => return Err(e.into()),
        }
    }
    bail!("{}", yori_net::join::WRONG_CODE)
}

/// Show the machine's key and the six digits, ask the person joining
/// whether the inviter's screen shows the same, and wait for the
/// inviter's answer too: what joining gave.
async fn compare(joining: Joining, reached: &Candidate) -> Result<Joined> {
    let digits = joining.code().digits();
    let fingerprint = joining.machine_key().fingerprint();
    match &reached.at {
        JoinAt::Addresses { .. } => println!("the machine at {} has key {fingerprint}", reached.shown),
        JoinAt::Relay(by_key) => println!("the machine at the relay {} has key {fingerprint}", by_key.relay.host),
    }
    let question = format!("does the screen of whoever invited you show {}?", shown_code(&digits));
    if !crate::trust::confirmed(&question)? {
        // Said to the machine too, so the inviter is told.
        let _ = joining.confirm(false).await;
        bail!("the codes didn't match: nothing was recorded");
    }
    println!("waiting for whoever invited you to say yes too");
    joining.confirm(true).await
}

/// Record the machine just joined in this home, as the app does
/// ([`Client::record_joined`]: reached through its relay, it is dialed
/// through it from now on; reached at an address, it is dialed at `at`,
/// and its home relay is kept for its owner to turn on). How this home
/// lists it then.
async fn record(here: &mut Conn, home: &Client, joined: &Joined, at: Option<String>) -> Result<MachineInfo> {
    let at = at.context("it answered at no address: say where it is with --at")?;
    home.record_joined(joined, &at).await.context("you joined, but this home couldn't record the machine")?;
    let listed = crate::machines::machines(here).await?;
    let key = *joined.key.as_bytes();
    listed.into_iter().find(|m| m.key == key).context("you joined, but this home doesn't list the machine")
}

/// Like `yori attach`: the session's terminal if it has one, else its list.
async fn attach(
    machine: MachineInfo,
    joined: &Joined,
    dials: &yori_client::Dials,
    saying: &crate::saying::Saying,
) -> Result<()> {
    let name = machine.name.clone();
    let target = Target::On(Box::new(machine));
    let mut conn = target.connect(dials).await?;
    let sessions = crate::list(&mut conn).await?;
    let Some(session) = sessions.iter().find(|s| s.id == joined.session) else {
        println!("{} has no terminals now", joined.session_name);
        return Ok(());
    };
    match session.terminals.as_slice() {
        [_] => {
            let shown = session.name.clone();
            // Attached through the client crate, on a connection of its own:
            // this one's end told first, so it never lands after a refusal
            // that one is told.
            conn.close().await;
            crate::attach::run(target, shown.clone(), shown, dials, saying).await
        }
        _ => {
            for line in crate::listing(std::slice::from_ref(session), conn.version >= yori_proto::SEEN_SINCE) {
                println!("{line}");
            }
            println!("attach one with `yori attach --on {name} <terminal>`");
            Ok(())
        }
    }
}

/// The machines nearby announcing the key code's tag `tag`: each as it is
/// shown, its addresses, and the fingerprint its key must have (anyone on
/// the LAN can announce any tag: the six digits both people compare are
/// what tell the real one). More than one is said, listing them.
async fn nearby_with(here: &mut Conn, tag: u16) -> Result<Vec<Candidate>> {
    let ServerMsg::Nearby { machines, .. } = here.request(|id| ClientMsg::Nearby { id }).await? else {
        bail!("this machine's daemon didn't say what is nearby")
    };
    let found: Vec<Candidate> = machines
        .into_iter()
        .filter(|m| m.tag == Some(tag) && !m.addresses.is_empty())
        .map(|m| Candidate {
            shown: format!("{} ({})", yori_net::name::peer_text(&m.name), m.fingerprint.short()),
            at: JoinAt::Addresses { addresses: m.addresses, expect: Expect::Fingerprint(m.fingerprint) },
        })
        .collect();
    if found.len() > 1 {
        let listed: Vec<&str> = found.iter().map(|candidate| candidate.shown.as_str()).collect();
        println!("{} machines nearby announce this key code: {}; trying each in turn", found.len(), listed.join(", "));
    }
    if found.is_empty() {
        bail!(
            "no machine on this network announces that key code: whoever invited you must be waiting at `yori \
             invite`, on this network; or say where their machine is: `yori join <key code> --at <address>`"
        );
    }
    Ok(found)
}
