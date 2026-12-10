//! A man in the middle of a pairing (S-032):
//! `w.machine("mallory").in_the_middle(&laptop, &studio)`.
//!
//! Mallory isn't a daemon: he is the harness, holding a key of his own,
//! and runs `crates/net`'s own pairing code on both sides. The laptop is
//! given his address in place of studio's (`address_for`): he answers the
//! laptop's pairing as if he were studio (passing on studio's name), and
//! pairs with studio himself as if he were the laptop. He terminates TLS on
//! both sides, so each side's TLS session is with him, and he runs the
//! exchange with each: the codes the two people are shown come from two
//! sessions, and differ. He says yes on both sides, so only the people's
//! answers stop him.
//!
//! Every socket of his is on loopback: his listener at a port the OS
//! picks, reached from the laptop through a link of the run's network,
//! and his dial to studio through another.

use crate::net::{Link, Net};
use crate::transcript::Steps;
use crate::{Machine, World};
use anyhow::{Context as _, Result, anyhow, bail};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use yori_net::pair::{self, Msg, Session, Side, Wire};
use yori_net::quic::{ALPN_PAIR, Connection, Dialer, Listener, Timers};
use yori_net::tls::Expect;
use yori_net::{DeviceKey, PublicKey};

/// Someone in the middle of one machine's pairing with another.
pub struct Mallory {
    name: String,
    key: PublicKey,
    /// The link the dialing machine reaches him through.
    from: Link,
    from_name: String,
    seen: Arc<Mutex<Seen>>,
    task: tokio::task::AbortHandle,
    steps: Arc<Steps>,
}

/// What he saw: the code of each side's session with him, as he computed
/// it (`None` until that exchange was done), and how each ended.
#[derive(Default, Debug)]
struct Seen {
    with_dialer: Option<String>,
    with_accepter: Option<String>,
    ended: Vec<String>,
}

impl Drop for Mallory {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Mallory {
    /// His key: nobody should end up trusting it.
    pub fn key(&self) -> PublicKey {
        self.key
    }

    /// His name, as the story calls him.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The address `machine` (the one that dials) is given for the machine
    /// it means to pair with: his, through the run's network.
    pub fn address_for(&self, machine: &Machine) -> Result<SocketAddr> {
        if machine.name() != self.from_name {
            bail!("{} is in the middle of {}'s pairing, not {}'s", self.name, self.from_name, machine.name());
        }
        self.from.address_of(self.name.as_str())
    }

    /// He completed an exchange with each side, `dialing` (at the machine
    /// that dialed) was shown his session's code with it, `accepting` his
    /// session's with the other, and the two codes differ.
    pub async fn made_the_codes_differ(&self, dialing: &crate::Person, accepting: &crate::Person) -> Result<()> {
        // Each person is shown their code once their side of the exchange
        // is done, which may be a moment before his is.
        let codes = crate::wait::poll(crate::CHECK_TIMEOUT, || async {
            let seen = self.seen.lock().unwrap();
            seen.with_dialer.clone().zip(seen.with_accepter.clone()).ok_or(())
        })
        .await
        .ok();
        let result = (|| {
            let ended = self.seen.lock().unwrap().ended.clone();
            let Some((with_dialer, with_accepter)) = &codes else {
                bail!("{} didn't complete an exchange with both sides: {ended:?}", self.name);
            };
            if dialing.code_shown()? != *with_dialer || accepting.code_shown()? != *with_accepter {
                bail!("{dialing} and {accepting} weren't shown the codes of their sessions with {}", self.name);
            }
            if with_dialer == with_accepter {
                bail!("both of {}'s sessions gave the same code", self.name);
            }
            Ok(())
        })();
        let what = format!(
            "ran the exchange with each side: {dialing} and {accepting} were each shown their own session's code              with him, and the two differ"
        );
        self.steps.record_now(&self.name, what, result)
    }
}

impl<'w> crate::MachineBuilder<'w> {
    /// Not a machine with a daemon: someone in the middle of `from`'s
    /// pairing with `to`, who answers `from` as if he were `to` and pairs
    /// with `to` himself.
    pub async fn in_the_middle(self, from: &Machine, to: &Machine) -> Result<Mallory> {
        let (world, name) = self.into_parts();
        let steps = world.steps();
        let what = format!(
            "is in the middle: {} is given his address for {}; he answers it as {} and pairs with {} himself",
            from.name(),
            to.name(),
            to.name(),
            to.name()
        );
        let net = world.net().clone();
        steps.record(&name, what, start(world, &name, from, to, net, steps.clone())).await
    }
}

async fn start(
    world: &World,
    name: &str,
    from: &Machine,
    to: &Machine,
    net: Net,
    steps: Arc<Steps>,
) -> Result<Mallory> {
    if world.machine_named(name) {
        bail!("there is already a machine called {name}");
    }
    let key = DeviceKey::generate()?;
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").context("a socket for the man in the middle")?;
    let listener = Listener::on(socket, &key, Timers::default(), Arc::new(|_| {}), None)?;
    let link_in = net.link(from.name(), name)?;
    link_in.listens_at(name, listener.local_addr())?;
    let link_out = net.link(name, to.name())?;
    let seen = Arc::new(Mutex::new(Seen::default()));
    let task = tokio::spawn(relay(listener, key.clone(), to.clone(), link_out, seen.clone())).abort_handle();
    Ok(Mallory {
        name: name.into(),
        key: key.public(),
        from: link_in,
        from_name: from.name().into(),
        seen,
        task,
        steps,
    })
}

/// Take the dialer's pairing, one at a time, each run through to its end.
async fn relay(mut listener: Listener, key: DeviceKey, to: Machine, link: Link, seen: Arc<Mutex<Seen>>) {
    while let Some(conn) = listener.accept().await {
        let ended = match in_the_middle(&conn, &key, &to, &link, &seen).await {
            Ok(()) => "both sides went on to the confirmation".to_string(),
            Err(e) => format!("{e:#}"),
        };
        seen.lock().unwrap().ended.push(ended);
        conn.close_within(Duration::from_secs(2)).await;
    }
}

async fn in_the_middle(
    dialer: &Connection,
    key: &DeviceKey,
    to: &Machine,
    link: &Link,
    seen: &Mutex<Seen>,
) -> Result<()> {
    let (send, recv) = dialer.accept_stream(pair::message_time()).await?;
    let mut d = Wire::new(pair::major_of(dialer)?, recv, send);
    let (hello, letter) = dialers_opening(&mut d).await?;
    // To studio, as himself, through the run's link.
    let at = to.learns_its_endpoint().await?.ok_or_else(|| anyhow!("{} doesn't listen", to.name()))?;
    link.listens_at(to.name(), at)?;
    let target = link.address_of(to.name())?;
    let accepter = Dialer::new(key.clone(), Timers::default())
        .dial(to.name(), &[target.to_string()], Expect::Any, ALPN_PAIR)
        .await?;
    let (send, recv) = accepter.open_stream().await?;
    let mut a = Wire::new(pair::major_of(&accepter)?, recv, send);
    // As the dialer, but at no address and at no relay.
    a.send(&Msg::Hello(pair::Hello { addresses: Vec::new(), ..hello })).await?;
    a.send_home_relay(None).await?;
    if let Some(device) = letter {
        a.send(&Msg::LetInBy(device)).await?;
    }
    let welcome = match a.recv().await? {
        Msg::Welcome(w) => w,
        other => bail!("{} answered {}", to.name(), other.kind()),
    };
    a.recv_home_relay().await?;
    // To the dialer, as studio.
    d.send(&Msg::Welcome(pair::Welcome { addresses: Vec::new(), ..welcome })).await?;
    d.send_home_relay(None).await?;
    let with_dialer = Session::of(dialer, Side::Accepter, key.public())?;
    let with_accepter = Session::of(&accepter, Side::Dialer, key.public())?;
    // Each code kept as soon as its exchange is done.
    let (cd, ca) = tokio::join!(
        async {
            let c = pair::exchange(Side::Accepter, &with_dialer, &mut d).await;
            seen.lock().unwrap().with_dialer = c.as_ref().ok().map(pair::Code::shown);
            c
        },
        async {
            let c = pair::exchange(Side::Dialer, &with_accepter, &mut a).await;
            seen.lock().unwrap().with_accepter = c.as_ref().ok().map(pair::Code::shown);
            c
        }
    );
    let (_, _) = (cd?, ca?);
    // He says yes to both: only the people can stop him.
    let (rd, ra) = tokio::join!(
        pair::confirm(Side::Accepter, &mut d, async { true }, pair::people_time(), || {}),
        pair::confirm(Side::Dialer, &mut a, async { true }, pair::people_time(), || {})
    );
    match (rd, ra) {
        (Ok(()), Ok(())) => Ok(()),
        (d, a) => bail!("the dialer's side: {d:?}; the accepter's side: {a:?}"),
    }
}

/// What the dialer says before the accepter answers: its `Hello`; its
/// home relay, which he keeps to himself (he tells each side none); and,
/// pairing both ways, its `LetInBy`, the device it names to let studio
/// in, which he passes on as his own (the letter).
async fn dialers_opening(d: &mut Wire) -> Result<(pair::Hello, Option<[u8; 32]>)> {
    let Msg::Hello(hello) = d.recv().await? else { bail!("the dialer didn't say hello") };
    d.recv_home_relay().await?;
    if !matches!(hello.purpose, pair::Purpose::Pair { both: true }) {
        return Ok((hello, None));
    }
    match d.recv().await? {
        Msg::LetInBy(device) => Ok((hello, Some(device))),
        other => bail!("the dialer sent {} where LetInBy was due", other.kind()),
    }
}
