//! The server's addresses as `yori connect` writes and reads them: where
//! this home dials it, its SSH host, and the SSH address it is recorded
//! with.

/// The host of a `host:port` or `[v6]:port` address.
pub(super) fn address_host(address: &str) -> Option<&str> {
    let (host, _) = address.rsplit_once(':')?;
    Some(host.trim_start_matches('[').trim_end_matches(']'))
}

/// `host:port`, with an IPv6 address in brackets.
pub(super) fn address(host: &str, port: u16) -> String {
    match host.parse::<std::net::Ipv6Addr>() {
        Ok(_) => format!("[{host}]:{port}"),
        Err(_) => format!("{host}:{port}"),
    }
}

/// The host part of `user@host`.
pub(super) fn host_of(destination: &str) -> &str {
    destination.rsplit_once('@').map_or(destination, |(_, h)| h)
}

/// The SSH address a destination is recorded as: as typed,
/// with `--port`; an `ssh://[user@]host[:port]` destination as its
/// `user@host` and its port (`--port` first, as ssh takes it), since the
/// editor is given an address and a port, never a URI.
pub(super) fn recorded_ssh(dest: &str, port: Option<u16>) -> yori_proto::SshAddress {
    let Some(uri) = dest.strip_prefix("ssh://") else {
        return yori_proto::SshAddress { address: dest.to_string(), port };
    };
    let uri = uri.strip_suffix('/').unwrap_or(uri);
    let (user, at) = match uri.rsplit_once('@') {
        Some((user, at)) => (Some(user), at),
        None => (None, uri),
    };
    // `[::1]:2222`, `[::1]`, `host:2222` or `host`.
    let (host, in_uri) = if let Some(rest) = at.strip_prefix('[') {
        match rest.split_once(']') {
            Some((host, tail)) => (host, tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok())),
            None => (at, None),
        }
    } else {
        match at.rsplit_once(':') {
            Some((host, p)) if p.parse::<u16>().is_ok() => (host, p.parse::<u16>().ok()),
            _ => (at, None),
        }
    };
    let address = match user {
        Some(user) => format!("{user}@{host}"),
        None => host.to_string(),
    };
    yori_proto::SshAddress { address, port: port.or(in_uri) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_written_as_dialing_reads_them() {
        assert_eq!(address("127.0.0.1", 4710), "127.0.0.1:4710");
        assert_eq!(address("studio.lan", 4710), "studio.lan:4710");
        assert_eq!(address("2001:db8::7", 4710), "[2001:db8::7]:4710");
        assert_eq!(address_host("[2001:db8::7]:4710"), Some("2001:db8::7"));
        assert_eq!(address_host("127.0.0.1:4710"), Some("127.0.0.1"));
        assert_eq!(host_of("alice@studio"), "studio");
        assert_eq!(host_of("studio"), "studio");
    }

    #[test]
    fn an_ssh_uri_is_recorded_as_its_address_and_port() {
        let at = |address: &str, port| yori_proto::SshAddress { address: address.into(), port };
        assert_eq!(recorded_ssh("alice@build", None), at("alice@build", None));
        assert_eq!(recorded_ssh("build", Some(2222)), at("build", Some(2222)));
        assert_eq!(recorded_ssh("ssh://alice@host:2222", None), at("alice@host", Some(2222)));
        assert_eq!(recorded_ssh("ssh://alice@host", None), at("alice@host", None));
        assert_eq!(recorded_ssh("ssh://host:2222/", None), at("host", Some(2222)));
        assert_eq!(recorded_ssh("ssh://alice@[::1]:2222", None), at("alice@::1", Some(2222)));
        assert_eq!(recorded_ssh("ssh://alice@[::1]", None), at("alice@::1", None));
        // `--port` first, as ssh takes it.
        assert_eq!(recorded_ssh("ssh://alice@host:2222", Some(22)), at("alice@host", Some(22)));
    }
}
