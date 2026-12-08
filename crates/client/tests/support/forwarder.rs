//! The network a contract test can reach a machine through ([`Forwarder`]).

use std::sync::Mutex;

/// A UDP forwarder on loopback between clients and one address, which can go
/// quiet (a partition, both ways): what a machine dialed through it hears
/// stops. Each sender has a socket of the forwarder's own towards the
/// address, as a router's address translation gives it, so two
/// connections of one client pass through side by side, each hearing only
/// its own answers. One sender's path can be cut alone. And it can refuse
/// (Linux): its port answers "port unreachable", as a machine with no
/// daemon listening does, until it listens again.
pub struct Forwarder {
    pub at: std::net::SocketAddr,
    shared: std::sync::Arc<Shared>,
    /// The task that takes what is sent to `at`; none while it refuses.
    out: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

struct Shared {
    at: std::net::SocketAddr,
    target: std::net::SocketAddr,
    quiet: std::sync::atomic::AtomicBool,
    /// Keeps the forwarder's address while it refuses (connected to itself,
    /// it takes datagrams from nobody), and sends what comes back then.
    held: tokio::net::UdpSocket,
    /// Takes what is sent to `at` while it listens, and sends what comes
    /// back then: macOS sends nothing from a connected socket to another
    /// address.
    front: Mutex<Option<std::sync::Arc<tokio::net::UdpSocket>>>,
    /// Each sender's socket towards the target, and the task passing its
    /// answers back.
    flows: Mutex<std::collections::HashMap<std::net::SocketAddr, Flow>>,
    /// Senders whose path is cut, both ways.
    cut: Mutex<std::collections::HashSet<std::net::SocketAddr>>,
}

struct Flow {
    back: std::sync::Arc<tokio::net::UdpSocket>,
    answers: tokio::task::JoinHandle<()>,
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        if let Some(out) = self.out.lock().unwrap().take() {
            out.abort();
        }
        for (_, flow) in self.shared.flows.lock().unwrap().drain() {
            flow.answers.abort();
        }
    }
}

impl Shared {
    fn passes(&self, sender: std::net::SocketAddr) -> bool {
        !self.quiet.load(std::sync::atomic::Ordering::Relaxed) && !self.cut.lock().unwrap().contains(&sender)
    }

    /// `sender`'s socket towards the target, made the first time.
    fn flow(self: &std::sync::Arc<Self>, sender: std::net::SocketAddr) -> std::sync::Arc<tokio::net::UdpSocket> {
        let mut flows = self.flows.lock().unwrap();
        if let Some(flow) = flows.get(&sender) {
            return flow.back.clone();
        }
        let back = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        back.set_nonblocking(true).unwrap();
        let back = std::sync::Arc::new(tokio::net::UdpSocket::from_std(back).unwrap());
        let (shared, socket) = (self.clone(), back.clone());
        let answers = tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, from)) = socket.recv_from(&mut buf).await {
                if from == shared.target && shared.passes(sender) {
                    let front = shared.front.lock().unwrap().clone();
                    let _ = front.as_deref().unwrap_or(&shared.held).send_to(&buf[..n], sender).await;
                }
            }
        });
        flows.insert(sender, Flow { back: back.clone(), answers });
        back
    }
}

impl Forwarder {
    /// A forwarder to `target` (on loopback).
    pub async fn to(target: std::net::SocketAddr) -> Forwarder {
        assert!(target.ip().is_loopback());
        let held = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = held.local_addr().unwrap();
        socket2::SockRef::from(&held).set_reuse_address(true).unwrap();
        held.connect(at).unwrap();
        held.set_nonblocking(true).unwrap();
        let shared = std::sync::Arc::new(Shared {
            at,
            target,
            quiet: std::sync::atomic::AtomicBool::new(false),
            held: tokio::net::UdpSocket::from_std(held).unwrap(),
            front: Mutex::new(None),
            flows: Mutex::new(std::collections::HashMap::new()),
            cut: Mutex::new(std::collections::HashSet::new()),
        });
        let forwarder = Forwarder { at, shared, out: Mutex::new(None) };
        forwarder.refuses(false);
        forwarder
    }

    /// Answer what is sent to it "port unreachable" (`true`: nothing
    /// takes its datagrams, so the OS does, on Linux), or listen again.
    pub fn refuses(&self, refuses: bool) {
        let mut out = self.out.lock().unwrap();
        if let Some(task) = out.take() {
            // Its socket goes with it, once it is polled no more.
            task.abort();
        }
        *self.shared.front.lock().unwrap() = None;
        if refuses {
            return;
        }
        let front = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
        front.set_reuse_address(true).unwrap();
        front.bind(&self.shared.at.into()).unwrap();
        front.set_nonblocking(true).unwrap();
        let front = std::sync::Arc::new(tokio::net::UdpSocket::from_std(front.into()).unwrap());
        *self.shared.front.lock().unwrap() = Some(front.clone());
        let shared = self.shared.clone();
        *out = Some(tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            while let Ok((n, from)) = front.recv_from(&mut buf).await {
                if shared.passes(from) {
                    let back = shared.flow(from);
                    let _ = back.send_to(&buf[..n], shared.target).await;
                }
            }
        }));
    }

    /// Cut the paths of every sender it has passed so far, both ways and
    /// for good; a sender that comes after passes.
    #[cfg(target_os = "linux")]
    pub fn cuts_the_senders_so_far(&self) {
        let senders: Vec<_> = self.shared.flows.lock().unwrap().keys().copied().collect();
        self.shared.cut.lock().unwrap().extend(senders);
    }

    /// Drop everything both ways (`true`), or pass it again.
    pub fn quiet(&self, quiet: bool) {
        self.shared.quiet.store(quiet, std::sync::atomic::Ordering::Relaxed);
    }
}
