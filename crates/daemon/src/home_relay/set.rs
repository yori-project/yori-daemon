//! Changing this machine's `network.relay` setting live (`ClientMsg::SetHomeRelay`)
//! and persisting it to `config.toml`.

use crate::settings::HomeRelay;
use crate::{Conn, Daemon, log};
use anyhow::{Result, anyhow, bail};

/// Parsed target of a `SetHomeRelay` request.
struct Requested {
    setting: HomeRelay,
    written: Option<String>,
}

impl Daemon {
    /// Owner of the machine only: set `network.relay` in `config.toml` to
    /// `Some(relay)` (a relay address or `"off"`), or remove it when `None`
    /// (resetting to Yori's default hosted relays), and apply live.
    pub(crate) async fn set_home_relay(&self, conn: &Conn, relay: Option<String>) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can change its relay");
        }
        let requested = parse_requested(relay)?;
        self.guard_self_lockout(conn, &requested.setting)?;
        let _one = self.trust.changing.lock().await;
        if let Some(home) = &self.config.home {
            crate::settings::edit::write_network_relay(home, requested.written.as_deref())?;
        }
        self.log_relay_change(&requested.setting);
        self.home_relay_setting.send_replace(requested.setting);
        self.trust.changed.send_modify(|n| *n += 1);
        Ok(())
    }

    /// Refuse disabling relays while the caller is connected through the relay,
    /// since doing so would sever the caller's only path to this machine.
    fn guard_self_lockout(&self, conn: &Conn, next: &HomeRelay) -> Result<()> {
        let removes_relay =
            *next == HomeRelay::Off || (*next == HomeRelay::Unnamed && self.config.hosted_relays.is_empty());
        if removes_relay && self.reaches_through_relay(conn) {
            bail!(
                "this device reaches this machine through its relay now, so turning the relay off would leave it no \
                 way here: change it from a network this machine can be reached on at its addresses"
            );
        }
        Ok(())
    }

    fn log_relay_change(&self, next: &HomeRelay) {
        match next {
            HomeRelay::At(addr) => log!(self.config.log, "yori: home relay set to {addr}"),
            HomeRelay::Off => log!(self.config.log, "yori: home relay turned off"),
            HomeRelay::Unnamed => log!(self.config.log, "yori: home relay reset to default"),
            HomeRelay::Unreadable => {}
        }
    }
}

fn parse_requested(relay: Option<String>) -> Result<Requested> {
    let Some(raw) = relay else {
        return Ok(Requested { setting: HomeRelay::hosted(), written: None });
    };
    let setting = HomeRelay::read(&toml::Value::String(raw)).map_err(|why| anyhow!("{why}"))?;
    let written = match &setting {
        HomeRelay::At(addr) => Some(addr.to_string()),
        HomeRelay::Off => Some("off".to_string()),
        HomeRelay::Unnamed | HomeRelay::Unreadable => None,
    };
    Ok(Requested { setting, written })
}
