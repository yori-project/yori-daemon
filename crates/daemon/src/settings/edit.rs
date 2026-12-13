//! Updating `YORI_HOME/config.toml` atomically when an owner changes
//! `network.relay` from the app or CLI.

use super::{MAX_SETTINGS_FILE, SETTINGS_FILE};
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use toml::Value;

/// Set `network.relay` in `home/config.toml` to `Some(value)` (a relay address
/// or `"off"`), or remove it when `None` (resetting to Yori's default hosted
/// relays). Refuses to overwrite an existing unreadable or invalid file.
pub fn write_network_relay(home: &Path, relay: Option<&str>) -> Result<()> {
    let path = home.join(SETTINGS_FILE);
    let mut table = load_table(&path)?;
    apply_network_relay(&mut table, relay)?;
    let rendered = toml::to_string_pretty(&table).context("rendering config.toml")?;
    yori_net::fs::write_private(&path, rendered.as_bytes()).with_context(|| format!("writing {}", path.display()))
}

fn load_table(path: &Path) -> Result<toml::Table> {
    match yori_net::fs::read_capped_following(path, MAX_SETTINGS_FILE) {
        yori_net::fs::Read::Missing => Ok(toml::Table::new()),
        yori_net::fs::Read::Unreadable(why) => bail!("{SETTINGS_FILE} can't be read ({why})"),
        yori_net::fs::Read::Bytes(bytes) => {
            let text = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{SETTINGS_FILE} isn't UTF-8 text"))?;
            text.parse().map_err(|e| anyhow::anyhow!("{SETTINGS_FILE} isn't valid TOML ({e})"))
        }
    }
}

fn apply_network_relay(table: &mut toml::Table, relay: Option<&str>) -> Result<()> {
    match relay {
        Some(value) => {
            let network = ensure_network_table(table)?;
            network.insert("relay".to_string(), Value::String(value.to_string()));
        }
        None => {
            if let Some(entry) = table.get_mut("network") {
                let Some(network) = entry.as_table_mut() else {
                    bail!("{SETTINGS_FILE}: `network` must be a table ([network])");
                };
                network.remove("relay");
                if network.is_empty() {
                    table.remove("network");
                }
            }
        }
    }
    Ok(())
}

fn ensure_network_table(table: &mut toml::Table) -> Result<&mut toml::Table> {
    if !table.contains_key("network") {
        table.insert("network".to_string(), Value::Table(toml::Table::new()));
    }
    table
        .get_mut("network")
        .and_then(Value::as_table_mut)
        .ok_or_else(|| anyhow::anyhow!("{SETTINGS_FILE}: `network` must be a table ([network])"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{HomeRelay, Settings};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use yori_net::relay::RelayAddress;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("yori-settings-edit-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creates_updates_and_resets_network_relay_while_preserving_other_settings() {
        let dir = Scratch::new();
        std::fs::write(dir.path().join(SETTINGS_FILE), "name = \"dev\"\n\n[network]\nport = 4711\n").unwrap();

        write_network_relay(dir.path(), Some("relay.example.org:8443")).unwrap();
        let (loaded, said) = Settings::load(dir.path());
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(loaded.name.as_deref(), Some("dev"));
        assert_eq!(loaded.network.port, 4711);
        assert_eq!(loaded.network.relay, HomeRelay::At(RelayAddress::parse("relay.example.org:8443").unwrap()));

        write_network_relay(dir.path(), Some("off")).unwrap();
        assert_eq!(Settings::load(dir.path()).0.network.relay, HomeRelay::Off);

        write_network_relay(dir.path(), None).unwrap();
        let (reset, said) = Settings::load(dir.path());
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(reset.name.as_deref(), Some("dev"));
        assert_eq!(reset.network.port, 4711);
        assert_eq!(reset.network.relay, HomeRelay::hosted());
    }

    #[test]
    fn creates_config_from_scratch_and_refuses_corrupt_toml() {
        let dir = Scratch::new();
        write_network_relay(dir.path(), Some("relay.example.org")).unwrap();
        assert_eq!(
            Settings::load(dir.path()).0.network.relay,
            HomeRelay::At(RelayAddress::parse("relay.example.org").unwrap())
        );

        let broken = Scratch::new();
        std::fs::write(broken.path().join(SETTINGS_FILE), "not valid = [toml").unwrap();
        assert!(write_network_relay(broken.path(), None).is_err());
    }
}
