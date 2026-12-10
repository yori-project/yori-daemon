//! Dialing (`PairDial`): this daemon dials a machine with this machine's
//! key, runs the exchange as the dialer, and once both people said yes and
//! the other side said `Paired`, records it as a machine this home dials,
//! with the device it named to let this machine in there.

use super::at::PairAt;
use super::{Telling, answer_to, attempt_id, close_wait};
use crate::peer_relay::PeerRelay;
use crate::{Conn, Credit, Daemon, Lane, log};
use anyhow::{Result, anyhow, bail};
use tokio::sync::mpsc;
use yori_net::pair::{self, Msg, Session, Side, Wire};
use yori_net::quic::{self, Connection, Dialer, Ended};
use yori_net::tls::Expect;
use yori_net::trust::{Gives, NewMachine};
use yori_net::{DeviceKey, PublicKey};
use yori_proto::letter::Covers;
use yori_proto::{PairCode, PairEnd, PairPeer, ServerMsg};

/// What a person asked of a dial (`PairDial`): both ways or not, what to
/// call the machine, and the device that asked (its connection's key, this
/// machine's own on its own socket or from inside a terminal here), named
/// to the other side with `both`.
struct Asked {
    both: bool,
    name: Option<String>,
    by: PublicKey,
}

/// A dial that paired: the machine as it is called here, its fingerprint,
/// and the device it named to let this machine in there.
type Dialed = (String, yori_proto::Fingerprint, [u8; 32]);

impl Daemon {
    /// `PairDial`: pair with the machine at `address` (an address, or a
    /// `y1:` address), on a channel of its own.
    #[allow(clippy::too_many_arguments)] // one per field of `PairDial`
    pub(crate) async fn pair_dial(
        &self,
        conn: &Conn,
        id: u64,
        address: String,
        key: Option<[u8; 32]>,
        fingerprint: Option<yori_proto::Fingerprint>,
        both: bool,
        name: Option<String>,
    ) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can pair it with another");
        }
        self.not_handing_over()?;
        let me = self.pairing_key()?;
        let (address, key) = PairAt::read_with(&address, key)?;
        // A key given, or the fingerprint a machine announced nearby: any
        // other key at the address is refused in the TLS handshake, before
        // anything of pairing is said.
        let expect = match (key, fingerprint) {
            (Some(k), _) => {
                let k = PublicKey::from_bytes(k)?;
                if k == me.public() {
                    bail!("that is this machine's own key: a machine never pairs with itself");
                }
                if fingerprint.is_some_and(|f| f != k.fingerprint()) {
                    bail!("that key doesn't have the fingerprint given with it");
                }
                Expect::Key(k)
            }
            (None, Some(f)) => {
                if f == me.public().fingerprint() {
                    bail!("that is this machine's own fingerprint: a machine never pairs with itself");
                }
                Expect::Fingerprint(f)
            }
            (None, None) => Expect::Any,
        };
        conn.free_channel()?;
        let asked = Asked { both, name, by: conn.peer.letter_device(conn.caller, me.public()) };
        let (answers, answered) = mpsc::channel(4);
        let daemon = self.me.clone();
        let out = conn.out.clone();
        let first = ServerMsg::Pairing { id, pairing: self.pairing_info(None, None)? };
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let telling = Telling { out, channel };
                let ended = match daemon.upgrade() {
                    Some(d) => {
                        let dialing = d.dial_attempt(me, &address, expect, asked, &telling, answered);
                        dialing.await
                    }
                    None => Err(anyhow!("this daemon is stopping")),
                };
                let (end, why) = match ended {
                    Ok((name, fingerprint, let_in_by)) => {
                        let let_in_by = Some(let_in_by);
                        (PairEnd::Paired { name: name.clone(), fingerprint, let_in_by }, format!("paired with {name}"))
                    }
                    Err(e) => (PairEnd::Refused(format!("{e:#}")), format!("{e:#}")),
                };
                if telling.tell(ServerMsg::PairEnded(end)).await.is_ok() {
                    let _ = telling.tell(ServerMsg::PairClosed { why }).await;
                }
            })
        };
        self.open_lane(conn, Credit::new(), Lane::Pairing(answers), first, task).await.map(|_| ())
    }

    /// The dialing side of one pairing: the machine recorded, as it is
    /// called here, and the device it named to let this machine in.
    async fn dial_attempt(
        &self,
        me: DeviceKey,
        address: &PairAt,
        expect: Expect,
        asked: Asked,
        telling: &Telling,
        mut answers: mpsc::Receiver<(u64, bool)>,
    ) -> Result<Dialed> {
        let dialer =
            Dialer::new(me.clone(), self.pairing_timers()).patience(pair::message_time()).placed(self.relay_places());
        #[cfg(feature = "test-hooks")]
        let dialer = match self.config.pairing_offers {
            Some(names) => dialer.offering(names),
            None => dialer,
        };
        let conn = address.dial(&dialer, expect).await?;
        let result = self.dialed(&me, (&conn, address), asked, telling, &mut answers).await;
        let result = match (result, conn.ended()) {
            // What the other side said as it closed says more than what
            // failing to read or write did.
            (Err(_), Some(Ended::Refused(why) | Ended::Busy(why))) => Err(anyhow!("{why}")),
            (r, _) => r,
        };
        // Closed once the other end has read the last word, or soon after,
        // in the background: the person is told at once.
        tokio::spawn(async move { conn.close_within(close_wait()).await });
        result
    }

    async fn dialed(
        &self,
        me: &DeviceKey,
        (conn, address): (&Connection, &PairAt),
        Asked { both, name, by }: Asked,
        telling: &Telling,
        answers: &mut mpsc::Receiver<(u64, bool)>,
    ) -> Result<Dialed> {
        let session = Session::of(conn, Side::Dialer, me.public())?;
        let peer = conn.peer();
        // Before anything of pairing is said: room to record it here, so a
        // full trust store refuses now, not once the other side has
        // recorded this machine.
        self.store(|t| t.has_room_for(&peer, both))??;
        let (send, recv) = conn.open_stream().await?;
        let mut wire = Wire::new(pair::major_of(conn)?, recv, send);
        let (welcome, told) = self.says_hello(&mut wire, both.then_some(by)).await?;
        // Where it says it is, else where it was found.
        let came = PeerRelay::of(conn, told.or_else(|| address.relay()));
        let code = pair::exchange(Side::Dialer, &session, &mut wire).await?;
        let theirs = yori_net::name::usable_name(&welcome.name).unwrap_or_else(|| "unnamed".into());
        let attempt = attempt_id()?;
        telling
            .tell_soon(ServerMsg::PairCode(PairCode {
                attempt,
                peer: PairPeer {
                    name: theirs.clone(),
                    user: yori_net::name::clean_name(&welcome.user).unwrap_or_default(),
                    fingerprint: peer.fingerprint(),
                    key: *peer.as_bytes(),
                    address: address.address().unwrap_or_default().to_string(),
                },
                both,
                code: yori_proto::Code(code.digits()),
            }))
            .await?;
        let answer = answer_to(answers, attempt);
        let confirmed = telling.clone();
        let within = self.config.pair_answer_time;
        pair::confirm(Side::Dialer, &mut wire, answer, within, || confirmed.tell_now(ServerMsg::PairConfirmed)).await?;
        // Both said yes: the accepter records, then says so.
        let let_in_by = match wire.recv().await {
            Ok(Msg::Paired { let_in_by }) => let_in_by,
            Ok(Msg::Refused(why)) => bail!("{}: nothing was paired", yori_net::name::peer_text(&why)),
            Ok(other) => bail!(pair::Unpaired::Unknown(format!("{theirs} sent {} where Paired was due", other.kind()))),
            Err(e) => bail!(pair::Unpaired::Unknown(format!("{e:#}"))),
        };
        let letter = PublicKey::from_bytes(let_in_by)?;
        let told = welcome.addresses.iter().filter(|a| yori_net::address::parse(a, quic::PORT).is_ok());
        let addresses: Vec<String> = address.address().into_iter().map(str::to_string).chain(told.cloned()).collect();
        let called = name.unwrap_or_else(|| theirs.clone());
        let machine = {
            let _one = self.changing_trust.lock().await;
            let now = crate::identity::now();
            self.write_trust(move |t| {
                let new = NewMachine { key: peer, name: &called, addresses: &addresses, gives: Gives::Owner };
                let machine = came.record_at_the_dialer(t, new, both.then_some(theirs.as_str()), now)?;
                t.keep_letter(&peer, letter, Covers::Every)?;
                Ok(machine)
            })
            .await?
        };
        log!(
            self.config.log,
            "yori: paired with {} ({}): this machine is an owner of it{}",
            machine.name,
            peer.fingerprint().short(),
            if both { ", and it of this machine" } else { "" }
        );
        Ok((machine.name, peer.fingerprint(), let_in_by))
    }
}
