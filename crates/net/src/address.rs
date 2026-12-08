//! The addresses a machine is dialed at: what a person
//! typed (`dev`, `dev:4710`, `203.0.113.7`, `[2001:db8::7]:4710`) and what
//! a machine reported. Host names are resolved at each dial (a tailnet
//! name, DNS); an IP address is never looked up.

use anyhow::{Context as _, Result, bail};
use std::net::{IpAddr, SocketAddr};

/// The longest address kept.
pub const MAX_ADDRESS: usize = 255;

/// The most addresses a machine keeps.
pub const MAX_ADDRESSES: usize = 16;

/// The host and port `address` names (`port` when it says none).
pub fn parse(address: &str, port: u16) -> Result<(String, u16)> {
    let address = address.trim();
    if address.is_empty() || address.len() > MAX_ADDRESS {
        bail!("an address is a host name or an IP address, with a port if it isn't {port}");
    }
    if let Ok(addr) = address.parse::<SocketAddr>() {
        return Ok((addr.ip().to_string(), addr.port()));
    }
    if let Ok(ip) = address.parse::<IpAddr>() {
        return Ok((ip.to_string(), port));
    }
    if let Some(inner) = address.strip_prefix('[').and_then(|a| a.strip_suffix(']'))
        && let Ok(ip) = inner.parse::<IpAddr>()
    {
        return Ok((ip.to_string(), port));
    }
    let (host, port) = match address.rsplit_once(':') {
        Some((host, p)) => {
            (host, p.parse::<u16>().ok().filter(|p| *p > 0).context("a port is a number from 1 to 65535")?)
        }
        None => (address, port),
    };
    let label = |l: &str| !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if host.len() > 253 || !host.trim_end_matches('.').split('.').all(label) {
        bail!("{host:?} isn't a host name");
    }
    Ok((host.to_string(), port))
}

/// Every socket address `address` names now: itself, for an IP address;
/// otherwise what the host name resolves to.
pub async fn resolve(address: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let (host, port) = parse(address, port)?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let found: Vec<SocketAddr> = match tokio::net::lookup_host((host.as_str(), port)).await {
        Ok(found) => found.collect(),
        Err(_) => bail!("no such host"),
    };
    if found.is_empty() {
        bail!("no such host");
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_host_or_an_ip_with_or_without_a_port() {
        let p = |a: &str| parse(a, 4710).map_err(|e| e.to_string());
        assert_eq!(p("dev").unwrap(), ("dev".into(), 4710));
        assert_eq!(p("dev:5000").unwrap(), ("dev".into(), 5000));
        assert_eq!(p("studio.example.com.").unwrap(), ("studio.example.com.".into(), 4710));
        assert_eq!(p("203.0.113.7").unwrap(), ("203.0.113.7".into(), 4710));
        assert_eq!(p("203.0.113.7:9").unwrap(), ("203.0.113.7".into(), 9));
        assert_eq!(p("2001:db8::7").unwrap(), ("2001:db8::7".into(), 4710));
        assert_eq!(p("[2001:db8::7]").unwrap(), ("2001:db8::7".into(), 4710));
        assert_eq!(p("[::1]:4711").unwrap(), ("::1".into(), 4711));
        assert_eq!(p(" dev ").unwrap(), ("dev".into(), 4710));
        for bad in ["", "dev:", "dev:0", "dev:70000", "a b", "dev/x", "-:1:2", "x..y", &"a".repeat(300)] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn an_ip_address_is_never_looked_up() {
        assert_eq!(resolve("127.0.0.1:9", 4710).await.unwrap(), ["127.0.0.1:9".parse().unwrap()]);
        assert_eq!(resolve("::1", 4710).await.unwrap(), ["[::1]:4710".parse().unwrap()]);
    }
}
