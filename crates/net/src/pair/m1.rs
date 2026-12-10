//! Pairing's messages in major 1: each one `PairMessage`
//! (`proto/yori/pair/m1/`), turned into Yori's own [`Msg`] where it
//! arrives and checked there. A message whose `oneof` arrives unset is a
//! later release's, which this build doesn't know: refused, as a message
//! out of turn is.
//!
//! The messages fall in four groups, each turned by a function of its
//! own: the opening (`Hello`, `Welcome`, `HomeRelay`, `LetInBy`), the
//! exchange (`Commit`, `Nonce`, `Reveal`, `Confirm`), joining's (`Salt`,
//! `Proof`, `Joined`) and the endings (`Paired`, `Refused`).

use super::{Hello, MAX_CAPABILITIES, MAX_CAPABILITY, Msg, Purpose, Welcome};
use crate::relay::RelayAddress;
use crate::secret::Secret;
use crate::trust::TrustRole;
use crate::wire::yori::pair::m1 as wire;
use anyhow::{Context as _, Result, bail};
use prost::Message as _;
use wire::pair_message::Message as Case;

/// `msg` as its frame's body.
pub(super) fn encode(msg: &Msg) -> Vec<u8> {
    wire::PairMessage { message: Some(case(msg)) }.encode_to_vec()
}

/// The message a frame's body holds.
pub(super) fn decode(bytes: &[u8]) -> Result<Msg> {
    let message = wire::PairMessage::decode(bytes).context("an unreadable pairing message")?;
    let case = message.message.context("a pairing message this machine doesn't know")?;
    match case {
        Case::Hello(_) | Case::Welcome(_) | Case::HomeRelay(_) | Case::LetInBy(_) => opening(case),
        Case::Commit(_) | Case::Nonce(_) | Case::Reveal(_) | Case::Confirm(_) => exchange(case),
        Case::Salt(_) | Case::Proof(_) | Case::Joined(_) => joining(case),
        Case::Paired(_) | Case::Refused(_) => ending(case),
    }
}

fn case(msg: &Msg) -> Case {
    match msg {
        Msg::Hello(_) | Msg::Welcome(_) | Msg::HomeRelay(_) | Msg::LetInBy(_) => opening_case(msg),
        Msg::Commit(_) | Msg::Nonce(_) | Msg::Reveal(_) | Msg::Confirm(_) => exchange_case(msg),
        Msg::Salt(_) | Msg::Proof(_) | Msg::Joined { .. } => joining_case(msg),
        Msg::Paired { .. } | Msg::Refused(_) => ending_case(msg),
    }
}

fn opening_case(msg: &Msg) -> Case {
    match msg {
        Msg::Hello(hello) => Case::Hello(wire::Hello {
            purpose: Some(wire_purpose(&hello.purpose)),
            name: hello.name.clone(),
            user: hello.user.clone(),
            addresses: hello.addresses.clone(),
            capabilities: hello.capabilities.clone(),
        }),
        Msg::Welcome(w) => Case::Welcome(wire::Welcome {
            name: w.name.clone(),
            user: w.user.clone(),
            addresses: w.addresses.clone(),
            capabilities: w.capabilities.clone(),
        }),
        Msg::HomeRelay(relay) => Case::HomeRelay(wire::HomeRelay { relay: relay.as_ref().map(|r| r.to_string()) }),
        Msg::LetInBy(device) => Case::LetInBy(wire::LetInBy { device: device.to_vec() }),
        other => unreachable!("{} isn't of the opening", other.kind()),
    }
}

fn exchange_case(msg: &Msg) -> Case {
    match msg {
        Msg::Commit(commitment) => Case::Commit(wire::Commit { commitment: commitment.to_vec() }),
        Msg::Nonce(nonce) => Case::Nonce(wire::Nonce { nonce: nonce.expose().to_vec() }),
        Msg::Reveal(nonce) => Case::Reveal(wire::Reveal { nonce: nonce.expose().to_vec() }),
        Msg::Confirm(yes) => Case::Confirm(wire::Confirm { yes: *yes }),
        other => unreachable!("{} isn't of the exchange", other.kind()),
    }
}

fn joining_case(msg: &Msg) -> Case {
    match msg {
        Msg::Salt(salt) => Case::Salt(wire::Salt { salt: salt.to_vec() }),
        Msg::Proof(proof) => Case::Proof(wire::Proof { proof: proof.to_vec() }),
        Msg::Joined { session, session_name, role, let_in_by } => Case::Joined(wire::Joined {
            session: *session,
            session_name: session_name.clone(),
            role: wire_role(*role).into(),
            let_in_by: let_in_by.to_vec(),
        }),
        other => unreachable!("{} isn't joining's", other.kind()),
    }
}

fn ending_case(msg: &Msg) -> Case {
    match msg {
        Msg::Paired { let_in_by } => Case::Paired(wire::Paired { let_in_by: let_in_by.to_vec() }),
        Msg::Refused(why) => Case::Refused(wire::Refused { why: why.clone() }),
        other => unreachable!("{} isn't an ending", other.kind()),
    }
}

fn wire_purpose(purpose: &Purpose) -> wire::Purpose {
    let purpose = match purpose {
        Purpose::Pair { both } => wire::purpose::Purpose::Pair(wire::purpose::Pair { both: *both }),
        Purpose::Join { tag } => wire::purpose::Purpose::Join(wire::purpose::Join { tag: u32::from(*tag) }),
    };
    wire::Purpose { purpose: Some(purpose) }
}

fn wire_role(role: TrustRole) -> wire::Role {
    match role {
        TrustRole::Viewer => wire::Role::Viewer,
        TrustRole::Editor => wire::Role::Editor,
    }
}

fn opening(case: Case) -> Result<Msg> {
    Ok(match case {
        Case::Hello(h) => Msg::Hello(Hello {
            purpose: purpose(h.purpose.context("a Hello without a purpose")?)?,
            capabilities: capabilities(h.capabilities)?,
            name: h.name,
            user: h.user,
            addresses: h.addresses,
        }),
        Case::Welcome(w) => Msg::Welcome(Welcome {
            capabilities: capabilities(w.capabilities)?,
            name: w.name,
            user: w.user,
            addresses: w.addresses,
        }),
        Case::HomeRelay(h) => Msg::HomeRelay(h.relay.map(|r| RelayAddress::parse(&r)).transpose()?),
        Case::LetInBy(l) => Msg::LetInBy(exactly(l.device, "LetInBy's device")?),
        _ => unreachable!("only the opening's messages come here"),
    })
}

fn exchange(case: Case) -> Result<Msg> {
    Ok(match case {
        Case::Commit(c) => Msg::Commit(exactly(c.commitment, "Commit's commitment")?),
        Case::Nonce(n) => Msg::Nonce(Secret::new(exactly(n.nonce, "Nonce's nonce")?)),
        Case::Reveal(r) => Msg::Reveal(Secret::new(exactly(r.nonce, "Reveal's nonce")?)),
        Case::Confirm(c) => Msg::Confirm(c.yes),
        _ => unreachable!("only the exchange's messages come here"),
    })
}

fn joining(case: Case) -> Result<Msg> {
    Ok(match case {
        Case::Salt(s) => Msg::Salt(exactly(s.salt, "Salt's salt")?),
        Case::Proof(p) => Msg::Proof(exactly(p.proof, "Proof's proof")?),
        Case::Joined(j) => Msg::Joined {
            role: role(j.role())?,
            session: j.session,
            session_name: j.session_name,
            let_in_by: exactly(j.let_in_by, "Joined's device")?,
        },
        _ => unreachable!("only joining's messages come here"),
    })
}

fn ending(case: Case) -> Result<Msg> {
    Ok(match case {
        Case::Paired(p) => Msg::Paired { let_in_by: exactly(p.let_in_by, "Paired's device")? },
        Case::Refused(r) => Msg::Refused(r.why),
        _ => unreachable!("only the endings come here"),
    })
}

fn purpose(p: wire::Purpose) -> Result<Purpose> {
    match p.purpose.context("a Hello for a purpose this machine doesn't know")? {
        wire::purpose::Purpose::Pair(pair) => Ok(Purpose::Pair { both: pair.both }),
        wire::purpose::Purpose::Join(join) => {
            let tag = u16::try_from(join.tag).ok().with_context(|| format!("a key code's tag of {}", join.tag))?;
            Ok(Purpose::Join { tag })
        }
    }
}

/// The capabilities a hello or a welcome lists, checked against
/// [`MAX_CAPABILITIES`] and [`MAX_CAPABILITY`].
fn capabilities(listed: Vec<String>) -> Result<Vec<String>> {
    if listed.len() > MAX_CAPABILITIES {
        bail!("{} capabilities listed: the most is {MAX_CAPABILITIES}", listed.len());
    }
    if let Some(long) = listed.iter().find(|c| c.len() > MAX_CAPABILITY) {
        bail!("a capability of {} bytes: the most is {MAX_CAPABILITY}", long.len());
    }
    Ok(listed)
}

fn role(role: wire::Role) -> Result<TrustRole> {
    match role {
        wire::Role::Viewer => Ok(TrustRole::Viewer),
        wire::Role::Editor => Ok(TrustRole::Editor),
        wire::Role::Unspecified => bail!("Joined without a role this machine knows"),
    }
}

/// `bytes`, which must be `N` of them: `what` names them otherwise.
fn exactly<const N: usize>(bytes: Vec<u8>, what: &str) -> Result<[u8; N]> {
    let len = bytes.len();
    bytes.try_into().ok().with_context(|| format!("{what} of {len} bytes, not {N}"))
}

#[cfg(test)]
mod tests;
