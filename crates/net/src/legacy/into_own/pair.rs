//! Pairing's messages, each way. Legacy's `Hello` carries pairing's
//! version, which this build says as 3 and reads only at 3: a dialer at
//! another version is from before 0.1.1, and is told to update.

use crate::legacy::pair::{Hello, Msg, Nonce, Purpose, VERSION, Welcome};
use crate::legacy::relay::RelayAddress;
use crate::legacy::trust::TrustRole;
use crate::secret::Secret;
use anyhow::{Result, bail};

impl From<crate::pair::Msg> for Msg {
    fn from(msg: crate::pair::Msg) -> Msg {
        use crate::pair::Msg as Own;
        match msg {
            Own::Hello(_) | Own::Welcome(_) | Own::HomeRelay(_) | Own::LetInBy(_) => opening(msg),
            Own::Commit(_) | Own::Nonce(_) | Own::Reveal(_) | Own::Confirm(_) => exchange(msg),
            Own::Salt(_) | Own::Proof(_) | Own::Joined { .. } | Own::Paired { .. } | Own::Refused(_) => outcome(msg),
        }
    }
}

fn opening(msg: crate::pair::Msg) -> Msg {
    use crate::pair::Msg as Own;
    match msg {
        Own::Hello(h) => Msg::Hello(Hello {
            version: VERSION,
            purpose: h.purpose.into(),
            name: h.name,
            user: h.user,
            addresses: h.addresses,
        }),
        Own::Welcome(w) => Msg::Welcome(Welcome { name: w.name, user: w.user, addresses: w.addresses }),
        Own::HomeRelay(relay) => Msg::HomeRelay(relay.map(|r| RelayAddress(r.to_string()))),
        Own::LetInBy(device) => Msg::LetInBy(device),
        other => unreachable!("{} isn't of the opening", other.kind()),
    }
}

fn exchange(msg: crate::pair::Msg) -> Msg {
    use crate::pair::Msg as Own;
    match msg {
        Own::Commit(commitment) => Msg::Commit(commitment),
        Own::Nonce(nonce) => Msg::Nonce(Nonce(*nonce.expose())),
        Own::Reveal(nonce) => Msg::Reveal(Nonce(*nonce.expose())),
        Own::Confirm(yes) => Msg::Confirm(yes),
        other => unreachable!("{} isn't of the exchange", other.kind()),
    }
}

fn outcome(msg: crate::pair::Msg) -> Msg {
    use crate::pair::Msg as Own;
    match msg {
        Own::Salt(salt) => Msg::Salt(salt),
        Own::Proof(proof) => Msg::Proof(proof),
        Own::Joined { session, session_name, role, let_in_by } => {
            Msg::Joined { session, session_name, role: role.into(), let_in_by }
        }
        Own::Paired { let_in_by } => Msg::Paired { let_in_by },
        Own::Refused(why) => Msg::Refused(why),
        other => unreachable!("{} isn't an outcome", other.kind()),
    }
}

impl TryFrom<Msg> for crate::pair::Msg {
    type Error = anyhow::Error;

    fn try_from(msg: Msg) -> Result<crate::pair::Msg> {
        use crate::pair::Msg as Own;
        Ok(match msg {
            Msg::Hello(h) => Own::Hello(own_hello(h)?),
            Msg::Welcome(w) => Own::Welcome(crate::pair::Welcome {
                name: w.name,
                user: w.user,
                addresses: w.addresses,
                capabilities: Vec::new(),
            }),
            Msg::HomeRelay(relay) => {
                Own::HomeRelay(relay.map(|r| crate::relay::RelayAddress::parse(&r.0)).transpose()?)
            }
            Msg::Nonce(nonce) => Own::Nonce(Secret::new(nonce.0)),
            Msg::Reveal(nonce) => Own::Reveal(Secret::new(nonce.0)),
            Msg::Joined { session, session_name, role, let_in_by } => {
                Own::Joined { session, session_name, role: role.into(), let_in_by }
            }
            other => as_it_is(other),
        })
    }
}

/// A message whose fields are the same in legacy's and this build's.
fn as_it_is(msg: Msg) -> crate::pair::Msg {
    use crate::pair::Msg as Own;
    match msg {
        Msg::Commit(commitment) => Own::Commit(commitment),
        Msg::Confirm(yes) => Own::Confirm(yes),
        Msg::Paired { let_in_by } => Own::Paired { let_in_by },
        Msg::Refused(why) => Own::Refused(why),
        Msg::Salt(salt) => Own::Salt(salt),
        Msg::Proof(proof) => Own::Proof(proof),
        Msg::LetInBy(device) => Own::LetInBy(device),
        other => unreachable!("{other:?} converts by its fields"),
    }
}

/// A legacy hello, which must be at pairing version 3.
fn own_hello(h: Hello) -> Result<crate::pair::Hello> {
    if h.version != VERSION {
        bail!(
            "the device that dialed this machine speaks pairing version {}, and this machine pairs with Yori 0.1.1 \
             and later: update yori on the device that dialed (`yori update`), then try again",
            h.version
        );
    }
    let (purpose, capabilities) = (h.purpose.into(), Vec::new());
    Ok(crate::pair::Hello { purpose, name: h.name, user: h.user, addresses: h.addresses, capabilities })
}

impl From<crate::pair::Purpose> for Purpose {
    fn from(p: crate::pair::Purpose) -> Purpose {
        match p {
            crate::pair::Purpose::Pair { both } => Purpose::Pair { both },
            crate::pair::Purpose::Join { tag } => Purpose::Join { tag },
        }
    }
}

impl From<Purpose> for crate::pair::Purpose {
    fn from(p: Purpose) -> crate::pair::Purpose {
        match p {
            Purpose::Pair { both } => crate::pair::Purpose::Pair { both },
            Purpose::Join { tag } => crate::pair::Purpose::Join { tag },
        }
    }
}

impl From<crate::trust::TrustRole> for TrustRole {
    fn from(role: crate::trust::TrustRole) -> TrustRole {
        match role {
            crate::trust::TrustRole::Viewer => TrustRole::Viewer,
            crate::trust::TrustRole::Editor => TrustRole::Editor,
        }
    }
}

impl From<TrustRole> for crate::trust::TrustRole {
    fn from(role: TrustRole) -> crate::trust::TrustRole {
        match role {
            TrustRole::Viewer => crate::trust::TrustRole::Viewer,
            TrustRole::Editor => crate::trust::TrustRole::Editor,
        }
    }
}
