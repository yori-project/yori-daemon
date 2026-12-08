//! The window's side of one attempt: from the dialer's `Hello`, through the
//! exchange and the code shown to the window's client, to both people's yes
//! and the dialer recorded as a device, with the letter it named kept.

use super::greeting::Heard;
use super::{Telling, answer_to, attempt_id};
use crate::peer_relay::Dialer as PairedDialer;
use crate::{Daemon, log};
use anyhow::{Result, bail};
use tokio::sync::mpsc;
use tokio::time::Instant;
use yori_net::PublicKey;
use yori_net::pair::{self, Hello, Msg, Purpose, Session, Side, Wire};
use yori_net::quic::Connection;
use yori_proto::letter::Covers;
use yori_proto::{PairCode, PairPeer, ServerMsg};

/// How far a window's attempt got.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reached {
    Nothing,
    /// The exchange: its dialer may know the six digits.
    Exchange,
    /// The code was shown here.
    Code,
}

impl Daemon {
    /// One attempt on the window's side, from the dialer's `Hello` to
    /// `Paired`: the device recorded, as it is called here; or why not,
    /// and how far it got.
    pub(super) async fn accept_attempt(
        &self,
        conn: &Connection,
        read: Option<(Wire, Hello)>,
        since: Instant,
        telling: &Telling,
        answers: &mut mpsc::Receiver<(u64, bool)>,
    ) -> std::result::Result<(yori_net::trust::Device, Option<PublicKey>), (Reached, anyhow::Error)> {
        let mut reached = Reached::Nothing;
        self.accepted(conn, read, since, telling, answers, &mut reached).await.map_err(|e| (reached, e))
    }

    /// A `yori-pair` connection's steps before its code: its stream, the
    /// dialer's `Hello` and what follows it, this side's `Welcome`, and the
    /// exchange.
    async fn before_the_code(
        &self,
        conn: &Connection,
        read: Option<(Wire, Hello)>,
        me: PublicKey,
        reached: &mut Reached,
    ) -> Result<(Wire, Hello, Heard, pair::Code)> {
        let (mut wire, hello) = match read {
            Some(read) => read,
            None => {
                let (send, recv) = conn.accept_stream(pair::message_time()).await?;
                let mut wire = Wire::new(recv, send);
                let hello = match wire.recv().await? {
                    Msg::Hello(h) => h,
                    Msg::Refused(why) => bail!("{}", yori_net::name::peer_text(&why)),
                    other => return Err(wire.refuse_unexpected(&other, "Hello").await),
                };
                (wire, hello)
            }
        };
        let Purpose::Pair { both } = hello.purpose else {
            let why = pair::JOIN_AT_WINDOW;
            wire.refuse(why).await;
            bail!("{why}");
        };
        if hello.version != pair::VERSION {
            let why = super::other_version::refused(hello.version);
            wire.refuse(&why).await;
            bail!("{why}");
        }
        let session = Session::of(conn, Side::Accepter, me)?;
        let heard = self.welcomes(conn, &mut wire, both).await?;
        *reached = Reached::Exchange;
        let code = pair::exchange(Side::Accepter, &session, &mut wire).await?;
        Ok((wire, hello, heard, code))
    }

    async fn accepted(
        &self,
        conn: &Connection,
        read: Option<(Wire, Hello)>,
        since: Instant,
        telling: &Telling,
        answers: &mut mpsc::Receiver<(u64, bool)>,
        reached: &mut Reached,
    ) -> Result<(yori_net::trust::Device, Option<PublicKey>)> {
        let me = self.pairing_key()?.public();
        let opened_by = self.window_opener()?;
        // Everything before the code, from the stream opening to the
        // exchange, in one budget: a stranger who stalls holds the window's
        // one slot for at most this, never a budget per step.
        // What is left of it, from when the connection arrived.
        let left = pair::message_time().saturating_sub(since.elapsed());
        let before = tokio::time::timeout(left, self.before_the_code(conn, read, me, reached));
        let (mut wire, hello, Heard { came, letter }, code) = match before.await {
            Ok(r) => r?,
            Err(_) => bail!("it didn't reach a code within {} s", pair::message_time().as_secs()),
        };
        let Purpose::Pair { both } = hello.purpose else { bail!("only a pairing reaches a pairing window") };
        let peer = conn.peer();
        let offered = yori_net::name::usable_name(&hello.name).unwrap_or_else(|| "unnamed".into());
        let attempt = attempt_id()?;
        telling
            .tell_soon(ServerMsg::PairCode(PairCode {
                attempt,
                peer: PairPeer {
                    name: offered.clone(),
                    user: yori_net::name::clean_name(&hello.user).unwrap_or_default(),
                    fingerprint: peer.fingerprint(),
                    key: *peer.as_bytes(),
                    address: conn.remote().address_text(),
                },
                both,
                code: yori_proto::Code(code.digits()),
            }))
            .await?;
        // The people's time runs from now, when the code is shown.
        *reached = Reached::Code;
        let answer = answer_to(answers, attempt);
        let confirmed = telling.clone();
        let within = self.config.pair_answer_time;
        pair::confirm(Side::Accepter, &mut wire, answer, within, || confirmed.tell_now(ServerMsg::PairConfirmed))
            .await?;
        // Both said yes: written down, then told.
        let addresses = if hello.addresses.is_empty() && !self.config.lan.is_test() && !self.config.any_port {
            conn.remote().address().map(|at| at.ip().to_string()).into_iter().collect()
        } else {
            hello.addresses.clone()
        };
        let device = {
            let _one = self.changing_trust.lock().await;
            let now = crate::identity::now();
            self.write_trust(move |t| {
                let dialer = PairedDialer { key: peer, name: &offered, addresses: &addresses, both };
                let device = came.record_at_the_window(t, dialer, now)?;
                if let Some(by) = letter {
                    t.keep_letter(&peer, by, Covers::Every)?;
                }
                Ok(device)
            })
            .await?
        };
        if let Err(e) = wire.send(&Msg::Paired { let_in_by: *opened_by.as_bytes() }).await {
            log!(self.config.log, "yori: {} may not have heard it was paired: {e:#}", device.name);
        }
        log!(
            self.config.log,
            "yori: paired with {} ({}): it is an owner of this machine{}",
            device.name,
            peer.fingerprint().short(),
            if both { ", and this machine of it" } else { "" }
        );
        Ok((device, letter))
    }
}
