//! Two network namespaces of the test's own, joined by a veth pair, and
//! the test's sides run inside them as this user. Made and removed through
//! passwordless sudo; nothing of the host's own interfaces, routes or
//! namespaces is touched, and both namespaces are removed however the test
//! ends.
//!
//! The near one holds the dialer: its end of the pair has the address
//! [`NEAR_FIRST`] until the test gives it [`NEAR_SECOND`] and takes the
//! first away. The far one holds the relay and the listener, at [`FAR`].
//! A run that was killed leaves its namespaces behind: the next removes
//! them before it makes its own.

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub const NEAR_FIRST: &str = "10.77.0.11";
pub const NEAR_SECOND: &str = "10.77.0.12";
pub const FAR: &str = "10.77.0.1";
/// Each end's interface, inside its namespace.
pub const NEAR_LINK: &str = "n0";
pub const FAR_LINK: &str = "f0";

/// How long what the far side sends over IPv6 is held back while a
/// dual-stack test's handshakes race: well past a loopback handshake.
const IPV6_HELD_BACK: &str = "200ms";
/// A second pair joining them, made by [`Namespaces::second_link`], and
/// each end's address on it.
pub const NEAR_SECOND_LINK: &str = "n1";
pub const FAR_SECOND_LINK: &str = "f1";
pub const NEAR_ON_SECOND_LINK: &str = "10.78.0.11";
pub const FAR_ON_SECOND_LINK: &str = "10.78.0.1";

/// Behind a router ([`Namespaces::behind_a_router`]): the near
/// namespace's address, the router's on each side, and its links.
pub const NEAR_BEHIND: &str = "10.79.0.11";
pub const ROUTER_NEAR: &str = "10.79.0.1";
pub const ROUTER_FAR: &str = "10.77.0.2";
const ROUTER_NEAR_LINK: &str = "r1";
const ROUTER_FAR_LINK: &str = "r0";

/// IPv6 on the first pair ([`Namespaces::dual_stack`]): each end's
/// address, and the name the near one finds the far one's relay by, at
/// both families.
pub const NEAR_V6: &str = "fd77::11";
pub const FAR_V6: &str = "fd77::1";
pub const RELAY_NAME: &str = "relay.yori.test";

/// What tells a side which it is.
pub const SIDE_VAR: &str = "YORI_TEST_NETNS";

/// Run `sudo -n` with `args`, which must succeed: what it printed.
pub fn sudo(args: &[&str]) -> Output {
    let output = Command::new("sudo").arg("-n").args(args).output().expect("sudo isn't there");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "sudo {args:?} failed ({}): {said}", output.status);
    output
}

pub struct Namespaces {
    pub near: String,
    pub far: String,
    /// A router between them, when there is one.
    pub router: Option<String>,
}

impl Namespaces {
    /// Both namespaces, joined and up. Fails, saying so, where sudo needs
    /// a password: this test is never skipped where it is meant to run.
    pub fn make() -> Namespaces {
        sweep();
        let id = std::process::id();
        let namespaces = Namespaces { near: format!("yori-{id}-near"), far: format!("yori-{id}-far"), router: None };
        for name in [&namespaces.near, &namespaces.far] {
            sudo(&["ip", "netns", "add", name]);
        }
        let (near, far) = (namespaces.near.as_str(), namespaces.far.as_str());
        sudo(&["ip", "-n", near, "link", "add", NEAR_LINK, "type", "veth", "peer", "name", FAR_LINK, "netns", far]);
        sudo(&["ip", "-n", near, "addr", "add", &format!("{NEAR_FIRST}/24"), "dev", NEAR_LINK]);
        sudo(&["ip", "-n", far, "addr", "add", &format!("{FAR}/24"), "dev", FAR_LINK]);
        // An address that is taken away leaves the other one there.
        let promote = format!("net.ipv4.conf.{NEAR_LINK}.promote_secondaries=1");
        sudo(&["ip", "netns", "exec", near, "sysctl", "-qw", &promote]);
        for (name, link) in [(near, NEAR_LINK), (far, FAR_LINK)] {
            sudo(&["ip", "-n", name, "link", "set", "lo", "up"]);
            sudo(&["ip", "-n", name, "link", "set", link, "up"]);
        }
        // The near one's way out is its first link, as a machine's is the
        // network it joined.
        namespaces.near_default_route();
        namespaces
    }

    /// Three namespaces, named as [`Namespaces::make`]'s and a router's,
    /// with nothing in them yet: a test joins them as it needs.
    pub fn three() -> Namespaces {
        sweep();
        let id = std::process::id();
        let namespaces = Namespaces {
            near: format!("yori-{id}-near"),
            far: format!("yori-{id}-far"),
            router: Some(format!("yori-{id}-router")),
        };
        for name in [&namespaces.near, &namespaces.far] {
            sudo(&["ip", "netns", "add", name]);
        }
        namespaces
    }

    /// Three namespaces: the near one behind a router that masquerades it
    /// (a NAT, picking a random port for each new mapping), the router,
    /// and the far one at [`FAR`] beyond it, which has no route back to
    /// the near one but through the router's mappings.
    pub fn behind_a_router() -> Namespaces {
        sweep();
        let id = std::process::id();
        let router = format!("yori-{id}-router");
        let namespaces =
            Namespaces { near: format!("yori-{id}-near"), far: format!("yori-{id}-far"), router: Some(router.clone()) };
        let (near, far, router) = (namespaces.near.as_str(), namespaces.far.as_str(), router.as_str());
        for name in [near, far, router] {
            sudo(&["ip", "netns", "add", name]);
        }
        sudo(&[
            "ip",
            "-n",
            near,
            "link",
            "add",
            NEAR_LINK,
            "type",
            "veth",
            "peer",
            "name",
            ROUTER_NEAR_LINK,
            "netns",
            router,
        ]);
        sudo(&[
            "ip",
            "-n",
            far,
            "link",
            "add",
            FAR_LINK,
            "type",
            "veth",
            "peer",
            "name",
            ROUTER_FAR_LINK,
            "netns",
            router,
        ]);
        let addresses = [
            (near, NEAR_LINK, NEAR_BEHIND),
            (router, ROUTER_NEAR_LINK, ROUTER_NEAR),
            (router, ROUTER_FAR_LINK, ROUTER_FAR),
            (far, FAR_LINK, FAR),
        ];
        for (name, link, address) in addresses {
            sudo(&["ip", "-n", name, "addr", "add", &format!("{address}/24"), "dev", link]);
            sudo(&["ip", "-n", name, "link", "set", link, "up"]);
        }
        for name in [near, far, router] {
            sudo(&["ip", "-n", name, "link", "set", "lo", "up"]);
        }
        sudo(&["ip", "-n", near, "route", "replace", "default", "via", ROUTER_NEAR, "dev", NEAR_LINK]);
        sudo(&["ip", "netns", "exec", router, "sysctl", "-qw", "net.ipv4.ip_forward=1"]);
        let nft = ["ip", "netns", "exec", router, "nft"];
        sudo(&[&nft[..], &["add", "table", "ip", "nat"]].concat());
        let chain = "{ type nat hook postrouting priority 100 ; }";
        sudo(&[&nft[..], &["add", "chain", "ip", "nat", "out", chain]].concat());
        let rule = ["add", "rule", "ip", "nat", "out", "oifname", ROUTER_FAR_LINK, "masquerade", "random"];
        sudo(&[&nft[..], &rule[..]].concat());
        namespaces
    }

    /// IPv6 on the first pair too, beside IPv4, and a hosts file for the
    /// near namespace naming [`RELAY_NAME`] at the far end's address of
    /// each family (`ip netns exec` puts `/etc/netns/<name>/hosts` in
    /// place of `/etc/hosts` for what it runs; removed with the
    /// namespaces).
    pub fn dual_stack(&self) {
        let (near, far) = (self.near.as_str(), self.far.as_str());
        sudo(&["ip", "-n", near, "addr", "add", &format!("{NEAR_V6}/64"), "dev", NEAR_LINK, "nodad"]);
        sudo(&["ip", "-n", far, "addr", "add", &format!("{FAR_V6}/64"), "dev", FAR_LINK, "nodad"]);
        let hosts = format!("127.0.0.1 localhost\n{FAR} {RELAY_NAME}\n{FAR_V6} {RELAY_NAME}\n");
        let dir = format!("/etc/netns/{near}");
        sudo(&["mkdir", "-p", &dir]);
        sudo(&["sh", "-c", &format!("printf '{hosts}' > {dir}/hosts")]);
        // A machine's handshakes to its relay over each family race, and
        // whichever finishes first wins. What the far side sends over IPv6
        // is held back until the near one loses IPv4, so its handshake
        // over IPv4 wins while both still race: a relay that answers both
        // at once (a program of its own) would otherwise let either win.
        let tc = |args: &[&str]| sudo(&[&["ip", "netns", "exec", far, "tc"], args].concat());
        tc(&["qdisc", "add", "dev", FAR_LINK, "root", "handle", "1:", "prio"]);
        tc(&["qdisc", "add", "dev", FAR_LINK, "parent", "1:3", "handle", "30:", "netem", "delay", IPV6_HELD_BACK]);
        let ipv6 = ["filter", "add", "dev", FAR_LINK, "parent", "1:", "protocol", "ipv6", "prio", "1"];
        tc(&[&ipv6[..], &["u32", "match", "u32", "0", "0", "flowid", "1:3"]].concat());
    }

    /// The near namespace loses IPv4: its address, and with it its routes
    /// of that family. IPv6 is no longer held back ([`Self::dual_stack`]).
    pub fn near_loses_ipv4(&self) {
        sudo(&["ip", "netns", "exec", &self.far, "tc", "qdisc", "del", "dev", FAR_LINK, "root"]);
        sudo(&["ip", "-n", &self.near, "addr", "del", &format!("{NEAR_FIRST}/24"), "dev", NEAR_LINK]);
    }

    /// The router forgets every mapping it has (`conntrack -F`): what the
    /// near namespace sends next leaves from a new port, and what comes
    /// back to an old one is turned away, as when a NAT rebinds.
    pub fn router_forgets(&self) {
        let router = self.router.as_deref().expect("no router");
        sudo(&["ip", "netns", "exec", router, "conntrack", "-F"]);
    }

    /// The near namespace moves to another network: its link gains
    /// [`NEAR_SECOND`] and loses [`NEAR_FIRST`]. Done here, by the test
    /// itself, which may use sudo, never by a side, which runs without
    /// this user's groups.
    pub fn near_moves(&self) {
        sudo(&["ip", "-n", &self.near, "addr", "add", &format!("{NEAR_SECOND}/24"), "dev", NEAR_LINK]);
        sudo(&["ip", "-n", &self.near, "addr", "del", &format!("{NEAR_FIRST}/24"), "dev", NEAR_LINK]);
    }

    /// A second pair joining the namespaces, up, with an address at each
    /// end: nothing goes over it until a route says so
    /// ([`Namespaces::near_route_moves`]).
    pub fn second_link(&self) {
        let (near, far) = (self.near.as_str(), self.far.as_str());
        let peer = ["peer", "name", FAR_SECOND_LINK, "netns", far];
        sudo(&[&["ip", "-n", near, "link", "add", NEAR_SECOND_LINK, "type", "veth"][..], &peer[..]].concat());
        sudo(&["ip", "-n", near, "addr", "add", &format!("{NEAR_ON_SECOND_LINK}/24"), "dev", NEAR_SECOND_LINK]);
        sudo(&["ip", "-n", far, "addr", "add", &format!("{FAR_ON_SECOND_LINK}/24"), "dev", FAR_SECOND_LINK]);
        sudo(&["ip", "-n", near, "link", "set", NEAR_SECOND_LINK, "up"]);
        sudo(&["ip", "-n", far, "link", "set", FAR_SECOND_LINK, "up"]);
    }

    /// The near namespace's link is deleted and made again with the same
    /// name and address, its default route as before: another interface
    /// (another index) where the first was.
    pub fn near_link_made_again(&self) {
        let (near, far) = (self.near.as_str(), self.far.as_str());
        sudo(&["ip", "-n", near, "link", "del", NEAR_LINK]);
        sudo(&["ip", "-n", near, "link", "add", NEAR_LINK, "type", "veth", "peer", "name", FAR_LINK, "netns", far]);
        sudo(&["ip", "-n", near, "addr", "add", &format!("{NEAR_FIRST}/24"), "dev", NEAR_LINK]);
        sudo(&["ip", "-n", far, "addr", "add", &format!("{FAR}/24"), "dev", FAR_LINK]);
        sudo(&["ip", "-n", near, "link", "set", NEAR_LINK, "up"]);
        sudo(&["ip", "-n", far, "link", "set", FAR_LINK, "up"]);
        self.near_default_route();
    }

    /// The near namespace drops every UDP datagram that arrives on its
    /// second link: a network that carries what either side sends but
    /// brings nothing back, so no direct path is proved over it.
    pub fn second_link_answers_nothing(&self) {
        let nft = ["ip", "netns", "exec", self.near.as_str(), "nft"];
        sudo(&[&nft[..], &["add", "table", "inet", "yori"]].concat());
        let chain = "{ type filter hook input priority 0 ; }";
        sudo(&[&nft[..], &["add", "chain", "inet", "yori", "in", chain]].concat());
        let rule = ["add", "rule", "inet", "yori", "in", "iifname", NEAR_SECOND_LINK, "meta", "l4proto", "udp", "drop"];
        sudo(&[&nft[..], &rule[..]].concat());
    }

    /// The second link carries a default route of its own too, after the
    /// first's ([`Namespaces::second_link`]): the near side has two
    /// networks at once.
    pub fn second_default_route(&self) {
        let via = ["via", FAR_ON_SECOND_LINK, "dev", NEAR_SECOND_LINK, "metric", "200"];
        sudo(&[&["ip", "-n", &self.near, "route", "replace", "default"][..], &via[..]].concat());
    }

    /// The near namespace's second link drops and comes back, its default
    /// route with it.
    pub fn second_link_bounces(&self) {
        sudo(&["ip", "-n", &self.near, "link", "set", NEAR_SECOND_LINK, "down"]);
        sudo(&["ip", "-n", &self.near, "link", "set", NEAR_SECOND_LINK, "up"]);
        self.second_default_route();
    }

    /// The near namespace's link drops and comes back with the address it
    /// had, as a machine's does when it joins another network that leases
    /// it the same one.
    /// Its default route, which the link going down takes away, comes
    /// back as that network's would.
    pub fn near_link_bounces(&self) {
        sudo(&["ip", "-n", &self.near, "link", "set", NEAR_LINK, "down"]);
        sudo(&["ip", "-n", &self.near, "link", "set", NEAR_LINK, "up"]);
        self.near_default_route();
    }

    /// The near namespace's default route, through [`FAR`] on its first
    /// link.
    fn near_default_route(&self) {
        sudo(&["ip", "-n", &self.near, "route", "replace", "default", "via", FAR, "dev", NEAR_LINK]);
    }

    /// What the near namespace sends to [`FAR`] goes over the second link
    /// from now on, from its address there, and [`NEAR_FIRST`] stays: as
    /// when a tunnel takes a machine's routes.
    pub fn near_route_moves(&self) {
        let to = format!("{FAR}/32");
        sudo(&["ip", "-n", &self.near, "route", "add", &to, "via", FAR_ON_SECOND_LINK, "dev", NEAR_SECOND_LINK]);
    }

    /// A policy by source sends what the near namespace sends from
    /// [`NEAR_FIRST`] to [`FAR`] over the second link
    /// ([`Namespaces::second_link`]), while new traffic there still goes
    /// from [`NEAR_FIRST`] by the first.
    pub fn near_source_policy(&self) {
        let near = self.near.as_str();
        sudo(&[
            "ip",
            "-n",
            near,
            "route",
            "add",
            FAR,
            "via",
            FAR_ON_SECOND_LINK,
            "dev",
            NEAR_SECOND_LINK,
            "table",
            "77",
        ]);
        sudo(&["ip", "-n", near, "rule", "add", "from", NEAR_FIRST, "to", FAR, "table", "77"]);
    }

    /// The policy of [`Namespaces::near_source_policy`] is lifted.
    pub fn near_source_policy_lifted(&self) {
        sudo(&["ip", "-n", &self.near, "rule", "del", "from", NEAR_FIRST, "to", FAR, "table", "77"]);
    }

    /// The test named `test`, of this binary, run inside `namespace` as
    /// this user, with `vars` set.
    pub fn run(&self, namespace: &str, test: &str, vars: &[(&str, &str)]) -> Side {
        let me = std::env::current_exe().unwrap();
        let (uid, gid) = (unsafe { libc::getuid() }, unsafe { libc::getgid() });
        let mut command = Command::new("sudo");
        command.args(["-n", "ip", "netns", "exec", namespace, "setpriv"]);
        command.args([format!("--reuid={uid}"), format!("--regid={gid}"), "--clear-groups".into(), "--".into()]);
        command.arg("env");
        command.args(vars.iter().map(|(name, value)| format!("{name}={value}")));
        // The relay program a side starts (`yori_test_relay`): sudo passes
        // nothing of this process's environment on.
        if let Some(relay) = std::env::var_os(yori_test_relay::RELAY_BIN_VAR) {
            command.arg(format!("{}={}", yori_test_relay::RELAY_BIN_VAR, relay.to_string_lossy()));
        }
        command.arg(me).args(["--exact", test, "--ignored", "--nocapture"]);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let (lines, heard) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = lines.send(line);
            }
        });
        Side { stdin: child.stdin.take(), child, heard }
    }
}

impl Drop for Namespaces {
    fn drop(&mut self) {
        for name in [Some(&self.near), Some(&self.far), self.router.as_ref()].into_iter().flatten() {
            let _ = Command::new("sudo").args(["-n", "ip", "netns", "del", name]).status();
            let _ = Command::new("sudo").args(["-n", "rm", "-rf", &format!("/etc/netns/{name}")]).status();
        }
    }
}

/// One side, running in its namespace: what it prints, line by line.
pub struct Side {
    child: Child,
    stdin: Option<ChildStdin>,
    heard: mpsc::Receiver<String>,
}

impl Side {
    /// Tell it `line`, on its standard input.
    pub fn tell(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("told after it was done");
        writeln!(stdin, "{line}").unwrap();
    }

    /// The first line it prints that starts with `start`, within `within`.
    pub fn line_starting(&self, start: &str, within: Duration) -> String {
        let deadline = std::time::Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.heard.recv_timeout(left) {
                Ok(line) if line.starts_with(start) => return line,
                Ok(_) => {}
                Err(_) => panic!("no line starting {start:?} within {within:?}"),
            }
        }
    }

    /// It says `passed` and ends well, within `within`: a test binary
    /// that ran no test at all ends well too, and says nothing.
    pub fn passes(mut self, passed: &str, within: Duration) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.write_all(b"done\n");
        }
        self.line_starting(passed, within);
        let deadline = std::time::Instant::now() + within;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "a side failed: {status}");
                return;
            }
            assert!(std::time::Instant::now() < deadline, "a side didn't end within {within:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Side {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            // sudo passes the signal on to the side.
            unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
            let _ = self.child.wait();
        }
    }
}

/// The namespaces in `listed` (as `ip netns list` prints them) that a run
/// of this test made and left behind: named `yori-<pid>-near` or
/// `yori-<pid>-far` or `yori-<pid>-router`, for a pid that isn't `alive`
/// any more.
pub fn left_behind(listed: &str, alive: impl Fn(u32) -> bool) -> Vec<String> {
    let ours = |name: &str| {
        let rest = name.strip_prefix("yori-")?;
        let (pid, side) = rest.split_once('-')?;
        let pid: u32 = pid.parse().ok()?;
        (matches!(side, "near" | "far" | "router") && !alive(pid)).then(|| name.to_string())
    };
    listed.lines().filter_map(|line| line.split_whitespace().next()).filter_map(ours).collect()
}

/// Whether the process `pid` is there.
fn is_alive(pid: u32) -> bool {
    // Signal 0 checks that it could be signalled: it is there, whoever's.
    let checked = unsafe { libc::kill(pid as libc::pid_t, 0) };
    checked == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Remove what a run that was killed left: its namespaces, and with them
/// the capture tcpdump made in one (it ends with its interface).
fn sweep() {
    let listed = Command::new("ip").args(["netns", "list"]).output().expect("ip isn't there");
    for name in left_behind(&String::from_utf8_lossy(&listed.stdout), is_alive) {
        let _ = Command::new("sudo").args(["-n", "ip", "netns", "del", &name]).status();
        let _ = Command::new("sudo").args(["-n", "rm", "-rf", &format!("/etc/netns/{name}")]).status();
    }
}

#[test]
fn only_the_namespaces_a_run_that_is_gone_made_are_left_behind() {
    let listed =
        "yori-17-near (id: 3)\nyori-17-far (id: 4)\nyori-17-router\nyori-23-near\nyori-x-far\nyori-17-other\nhome\n";
    let alive = |pid| pid == 23;
    assert_eq!(left_behind(listed, alive), ["yori-17-near", "yori-17-far", "yori-17-router"]);
    assert!(left_behind(listed, |_| true).is_empty());
}
