//! What crossed the wire in a namespace: tcpdump, inside the namespace, writes
//! every UDP datagram, or every TCP segment, on one interface to a file, which
//! is read back here once it stops.

use std::io::{BufRead as _, BufReader};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One UDP datagram seen on the wire.
#[derive(Clone, Debug)]
pub struct Seen {
    pub from: Ipv4Addr,
    /// The port it was sent from.
    pub port: u16,
    pub to: SocketAddrV4,
    pub bytes: Vec<u8>,
}

/// How long tcpdump runs at most, longer than the test: one a killed run
/// leaves behind stops by itself, writing what it has.
const CAPTURE_FOR: &str = "600";

pub struct Capture {
    child: Child,
    /// Where tcpdump writes (a `.pcap` name its confinement lets it write).
    file: PathBuf,
    dir: PathBuf,
}

impl Capture {
    /// Capture the UDP that crosses `interface` in `namespace`, once
    /// tcpdump says it listens.
    pub fn start(namespace: &str, interface: &str) -> Capture {
        Capture::of(namespace, interface, "udp")
    }

    /// Capture the TCP that crosses `interface` in `namespace`.
    pub fn tcp(namespace: &str, interface: &str) -> Capture {
        Capture::of(namespace, interface, "tcp")
    }

    fn of(namespace: &str, interface: &str, protocol: &str) -> Capture {
        let dir = std::env::temp_dir().join(format!("yori-netns-{}-{interface}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("capture.pcap");
        let mut child = Command::new("sudo")
            .args(["-n", "ip", "netns", "exec", namespace, "timeout", "--signal=INT", CAPTURE_FOR])
            .args(["tcpdump", "-Z", "root", "-U", "--immediate-mode", "-n"])
            .args(["-i", interface, "-w"])
            .arg(&file)
            .arg(protocol)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (listening, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.starts_with("tcpdump: listening on") {
                    let _ = listening.send(());
                }
            }
        });
        heard.recv_timeout(Duration::from_secs(10)).expect("tcpdump never said it listens");
        Capture { child, file, dir }
    }

    /// Stop, and every datagram it saw.
    pub fn stop(self) -> Vec<Seen> {
        read(&self.stopped(), |_, frame| udp(frame))
    }

    /// Stop, and every TCP segment it saw.
    pub fn stop_tcp(self) -> Vec<Segment> {
        read(&self.stopped(), tcp)
    }

    /// Stop, and what it wrote.
    fn stopped(mut self) -> Vec<u8> {
        // sudo passes the signal on; tcpdump writes what it has and ends.
        unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGINT) };
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while self.child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < deadline, "tcpdump didn't stop");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::read(&self.file).expect("tcpdump wrote nothing")
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGINT) };
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What `each` finds in each Ethernet frame of a pcap file, given when it
/// was captured.
fn read<T>(pcap: &[u8], each: impl Fn(SystemTime, &[u8]) -> Option<T>) -> Vec<T> {
    assert!(pcap.len() >= 24, "no pcap header");
    let little = pcap[..4] == [0xd4, 0xc3, 0xb2, 0xa1] || pcap[..4] == [0x4d, 0x3c, 0xb2, 0xa1];
    let word = |at: usize| {
        let bytes: [u8; 4] = pcap[at..at + 4].try_into().unwrap();
        if little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) }
    };
    assert_eq!(word(20), 1, "not Ethernet");
    let (mut seen, mut at) = (Vec::new(), 24);
    while at + 16 <= pcap.len() {
        let len = word(at + 8) as usize;
        let frame = &pcap[at + 16..(at + 16 + len).min(pcap.len())];
        let captured = Duration::from_secs(word(at).into()) + Duration::from_micros(word(at + 4).into());
        seen.extend(each(UNIX_EPOCH + captured, frame));
        at += 16 + len;
    }
    seen
}

/// The UDP datagram in an Ethernet frame, if it holds one over IPv4.
fn udp(frame: &[u8]) -> Option<Seen> {
    let (from, to, udp) = ipv4(frame, 17)?;
    let port = u16::from_be_bytes([*udp.first()?, *udp.get(1)?]);
    let to_port = u16::from_be_bytes([*udp.get(2)?, *udp.get(3)?]);
    Some(Seen { from, port, to: SocketAddrV4::new(to, to_port), bytes: udp.get(8..)?.to_vec() })
}

/// One TCP segment seen on the wire, and when.
#[derive(Clone, Debug)]
pub struct Segment {
    pub from: SocketAddrV4,
    pub to: SocketAddrV4,
    /// Its flags byte (FIN 0x01, SYN 0x02, RST 0x04, ACK 0x10).
    pub flags: u8,
    pub at: SystemTime,
}

impl Segment {
    pub fn is_reset(&self) -> bool {
        self.flags & 0x04 != 0
    }

    pub fn is_fin(&self) -> bool {
        self.flags & 0x01 != 0
    }

    /// Whether it opens a connection: a SYN without an ACK.
    pub fn opens(&self) -> bool {
        self.flags & 0x12 == 0x02
    }
}

/// The TCP segment in an Ethernet frame captured `at`, if it holds one
/// over IPv4.
fn tcp(at: SystemTime, frame: &[u8]) -> Option<Segment> {
    let (from, to, tcp) = ipv4(frame, 6)?;
    let port = |at: usize| Some(u16::from_be_bytes([*tcp.get(at)?, *tcp.get(at + 1)?]));
    let (from, to) = (SocketAddrV4::new(from, port(0)?), SocketAddrV4::new(to, port(2)?));
    Some(Segment { from, to, flags: *tcp.get(13)?, at })
}

/// The source, destination and payload of an IPv4 packet of `protocol` in
/// an Ethernet frame.
fn ipv4(frame: &[u8], protocol: u8) -> Option<(Ipv4Addr, Ipv4Addr, &[u8])> {
    let ip = frame.get(14..).filter(|_| frame.get(12..14) == Some(&[0x08, 0x00]))?;
    let header = usize::from(*ip.first()? & 0x0f) * 4;
    (ip.get(9) == Some(&protocol)).then_some(())?;
    let from = Ipv4Addr::new(*ip.get(12)?, ip[13], ip[14], ip[15]);
    let to = Ipv4Addr::new(*ip.get(16)?, ip[17], ip[18], ip[19]);
    Some((from, to, ip.get(header..)?))
}
