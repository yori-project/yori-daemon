//! What this machine's daemon says of its direct paths: off while its networks
//! can't be read, when it goes through its relays alone. `yori net` and `yori
//! machines` say it.

use crate::Conn;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, DirectPaths, ServerMsg};

/// Whether this machine's daemon goes direct, as it says in `Net`.
async fn asked(conn: &mut Conn) -> Result<DirectPaths> {
    let ServerMsg::Net { net, .. } = conn.request(|id| ClientMsg::Net { id }).await? else {
        bail!("the daemon didn't say how its network is")
    };
    Ok(net.direct_paths)
}

/// Say, when this machine's daemon says direct paths are off, that they
/// are, and why.
pub async fn say_if_off(conn: &mut Conn) -> Result<()> {
    if let Some(off) = line(asked(conn).await?) {
        println!("{off}");
    }
    Ok(())
}

/// The line that says direct paths are off, and why; none while on.
pub fn line(direct_paths: DirectPaths) -> Option<&'static str> {
    match direct_paths {
        DirectPaths::On => None,
        DirectPaths::OffNetworksUnreadable => Some(
            "direct paths are off: this machine's networks can't be read; a move is noticed only when the relay stops \
             answering",
        ),
    }
}

/// `direct_paths` as `--json` writes it.
pub fn json(direct_paths: DirectPaths) -> &'static str {
    match direct_paths {
        DirectPaths::On => "on",
        DirectPaths::OffNetworksUnreadable => "off_networks_unreadable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_paths_off_says_why_and_on_says_nothing() {
        assert_eq!(line(DirectPaths::On), None);
        assert_eq!(
            line(DirectPaths::OffNetworksUnreadable),
            Some(
                "direct paths are off: this machine's networks can't be read; a move is noticed only when the relay \
                 stops answering"
            )
        );
        assert_eq!(
            (json(DirectPaths::On), json(DirectPaths::OffNetworksUnreadable)),
            ("on", "off_networks_unreadable")
        );
    }
}
