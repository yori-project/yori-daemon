//! What this home calls the server, and which of the machines it dials
//! the server is.

use super::addresses::address_host;
use yori_net::PublicKey;
use yori_net::name::shown_lines as shown;
use yori_proto::MachineInfo;

/// What this home calls the server, as far as it knows yet: the name it dials
/// it by here, else the one asked for (`--name`), else what the server calls
/// itself; the SSH host only before there is any name.
pub(super) struct Called {
    /// The machine this home dials there already, by its name here.
    pub(super) here: Option<String>,
    /// `--name`.
    pub(super) asked: Option<String>,
    /// The host of the SSH destination.
    pub(super) host: String,
}

impl Called {
    /// How the server is named in what this says, given what it calls
    /// itself (`theirs`), if that's known yet.
    pub(super) fn shown(&self, theirs: Option<&str>) -> String {
        let theirs = theirs.filter(|n| !n.trim().is_empty());
        shown(self.here.as_deref().or(self.asked.as_deref()).or(theirs).unwrap_or(&self.host))
    }
}

/// The server among the machines this home dials (`known`): those it
/// dials only at its SSH host, and, when its daemon said its key (`key`),
/// only the one with that key (as a key, never a name). The host is what
/// this machine's ssh reached; the key is only the server's word, so it
/// never names a machine elsewhere.
pub(super) fn dialed_at<'a>(known: &'a [MachineInfo], key: Option<&str>, host: &str) -> Vec<&'a MachineInfo> {
    let by_key = key.and_then(|k| PublicKey::parse(k).ok());
    let at_host = |m: &&MachineInfo| {
        !m.addresses.is_empty() && m.addresses.iter().all(|a| address_host(a).is_some_and(|h| h == host))
    };
    match by_key {
        Some(key) => known.iter().filter(at_host).filter(|m| m.key == *key.as_bytes()).collect(),
        None => known.iter().filter(at_host).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_proto::Gives;

    #[test]
    fn the_server_is_named_as_this_home_knows_it_and_by_its_host_only_before_it_has_a_name() {
        // The owner's sign-off run:
        // `yori connect yoritest2@dev --name testserver` said "dev:
        // restarted onto …" and "removed Yori from dev: …".
        let mut called = Called { here: None, asked: None, host: "dev".into() };
        assert_eq!(called.shown(None), "dev", "nothing else is known yet");
        assert_eq!(called.shown(Some(" ")), "dev");
        assert_eq!(called.shown(Some("dev-box")), "dev-box", "what it calls itself");
        called.asked = Some("testserver".into());
        assert_eq!(called.shown(Some("dev-box")), "testserver", "--name");
        // Dialed here already: the name it has here, which recording it
        // again keeps.
        called.here = Some("bench".into());
        assert_eq!(called.shown(Some("dev-box")), "bench");
        called.here = Some("bad\x1b[2Jname".into());
        assert_eq!(called.shown(None), "bad [2Jname");
    }

    #[test]
    fn the_server_is_the_machine_dialed_only_at_its_host_with_the_key_its_daemon_said() {
        let machine = |name: &str, key: &yori_net::PublicKey, addresses: &[&str]| MachineInfo {
            name: name.into(),
            fingerprint: key.fingerprint(),
            key: *key.as_bytes(),
            addresses: addresses.iter().map(|a| a.to_string()).collect(),
            gives: Gives::Owner,
            since: 0,
            refused: None,
            ssh: None,
            seen_ago: None,
            relay: None,
            let_in: vec![],
            is_sandbox: false,
        };
        let (a, b) = (yori_net::DeviceKey::generate().unwrap(), yori_net::DeviceKey::generate().unwrap());
        let (a, b) = (a.public(), b.public());
        let known = vec![
            machine("testserver", &a, &["dev:4710"]),
            machine("elsewhere", &b, &["dev:4710", "10.0.0.9:4710"]),
            machine("lab", &b, &["lab:4710"]),
        ];
        let names = |found: Vec<&MachineInfo>| found.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(dialed_at(&known, Some(&a.to_string()), "dev")), ["testserver"]);
        assert_eq!(names(dialed_at(&known, None, "dev")), ["testserver"]);
        // A key the server claims names nothing dialed elsewhere.
        assert!(dialed_at(&known, Some(&b.to_string()), "dev").is_empty());
        assert_eq!(names(dialed_at(&known, Some(&b.to_string()), "lab")), ["lab"]);
        assert!(dialed_at(&known, None, "studio").is_empty());
    }
}
