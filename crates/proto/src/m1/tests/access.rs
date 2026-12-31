//! Machines, trust and invites in major 1: each time read in whole
//! seconds, and a value out of range, a key of another length, a value of
//! a later release or a case missing refusing that message alone, naming
//! what was wrong.

use crate::m1::times::{ms_of, seconds_of};
use crate::m1::{Refusal, Request, Told, decode_request, decode_told};
use crate::wire::yori::client::m1 as wire;
use crate::{InviteInfo, MachineInfo, ServerMsg, TrustInfo, TrustedDevice, TrustedMember};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

/// `msg` as major 1 says it: each time since 1970 in milliseconds, so one
/// past what they hold (only a sample's) is the latest they do.
pub(super) fn as_major_1_says(msg: ServerMsg) -> ServerMsg {
    let time = |seconds: u64| seconds_of(ms_of(seconds));
    let device = |d: TrustedDevice| TrustedDevice { since: time(d.since), last_seen: d.last_seen.map(time), ..d };
    let member = |m: TrustedMember| TrustedMember { since: time(m.since), ..m };
    let invite = |i: InviteInfo| InviteInfo { expires: time(i.expires), ..i };
    let machine = |m: MachineInfo| MachineInfo {
        since: time(m.since),
        refused: m.refused.map(|r| crate::MachineRefused { since: time(r.since), ..r }),
        ..m
    };
    match msg {
        ServerMsg::Trust { id, trust } => ServerMsg::Trust {
            id,
            trust: TrustInfo {
                devices: trust.devices.into_iter().map(device).collect(),
                members: trust.members.into_iter().map(member).collect(),
            },
        },
        ServerMsg::Trusted { id, device: d } => ServerMsg::Trusted { id, device: device(d) },
        ServerMsg::Machines { id, machines } => {
            ServerMsg::Machines { id, machines: machines.into_iter().map(machine).collect() }
        }
        ServerMsg::MachineAdded { id, machine: m } => ServerMsg::MachineAdded { id, machine: machine(m) },
        ServerMsg::Invites { id, invites } => {
            ServerMsg::Invites { id, invites: invites.into_iter().map(invite).collect() }
        }
        ServerMsg::Inviting { id, invite: i, code } => ServerMsg::Inviting { id, invite: invite(i), code },
        other => other,
    }
}

fn request(message: ToDaemon) -> Vec<u8> {
    wire::ToDaemon { channel: 0, id: 6, message: Some(message) }.encode_to_vec()
}

/// Why `message`, a request with id 6, is refused alone.
fn refused(message: ToDaemon) -> String {
    match decode_request(&request(message)).unwrap() {
        Request::Refused(Refusal { id: 6, why }) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// Why `message`, an answer to request 9 and the envelope's field
/// `field`, can't be read.
fn unreadable(message: FromDaemon, field: u32) -> String {
    let frame = wire::FromDaemon { channel: 0, id: 9, message: Some(message) }.encode_to_vec();
    match decode_told(&frame).unwrap() {
        Told::Unreadable { channel: 0, id: 9, field: got, why } if got == field => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn a_time_is_said_in_milliseconds_and_read_in_whole_seconds() {
    let device = wire::TrustedDevice {
        name: "laptop".into(),
        fingerprint: vec![1; 8],
        key: vec![2; 32],
        added: wire::trusted_device::Added::Pair.into(),
        since_ms: 1_765_000_000_999,
        last_seen_ms: Some(1_765_000_060_000),
    };
    let frame = wire::FromDaemon { channel: 0, id: 3, message: Some(FromDaemon::Trusted(device)) }.encode_to_vec();
    let Told::Message { msg: ServerMsg::Trusted { device, .. }, .. } = decode_told(&frame).unwrap() else {
        panic!("not read")
    };
    assert_eq!((device.since, device.last_seen), (1_765_000_000, Some(1_765_000_060)));
    assert_eq!(ms_of(1_765_000_000), 1_765_000_000_000);
    assert_eq!(ms_of(u64::MAX), u64::MAX, "past what milliseconds hold: the latest they do");
}

#[test]
fn a_key_of_another_length_or_a_port_past_65535_refuses_the_request_naming_it() {
    let add = wire::TrustAdd { key: vec![7; 31], name: "laptop".into() };
    let why = refused(ToDaemon::TrustAdd(add));
    assert!(why.contains("31 bytes, not 32"), "{why}");

    let ssh = wire::SshAddress { address: "alice@build".into(), port: Some(70_000) };
    let why = refused(ToDaemon::MachineSsh(wire::MachineSsh { who: "build".into(), ssh: Some(ssh) }));
    assert!(why.contains("70000 is past 65535"), "{why}");
}

#[test]
fn a_role_or_a_reach_of_a_later_release_and_a_case_missing_refuse_the_request() {
    let invite = wire::Invite { session: "api".into(), role: 9, expires: 600 };
    assert!(refused(ToDaemon::Invite(invite)).contains("role 9"));

    let reached = wire::ReachedMachine { key: vec![7; 32], kind: 9 };
    assert!(refused(ToDaemon::ReachedMachine(reached)).contains("kind 9"));

    let why = refused(ToDaemon::Relay(wire::RelayAsk { ask: None }));
    assert!(why.contains("what is asked of relays is missing"), "{why}");
    let add = wire::MachineAdd { key: vec![7; 32], name: "studio".into(), ..Default::default() };
    let why = refused(ToDaemon::MachineAdd(add));
    assert!(why.contains("what the machine gives is missing"), "{why}");
}

/// An answer this build can't read keeps the id of what it answers: a
/// reason direct paths are off from a later release, a machine's home
/// relay with nothing said, or a fingerprint of another length.
#[test]
fn an_answer_of_a_later_release_or_missing_a_case_answers_its_request_so() {
    let net = wire::NetStatus { direct_paths: 7, ..Default::default() };
    assert!(unreadable(FromDaemon::Net(net), 61).contains("direct paths 7"));

    let machine = wire::MachineInfo {
        fingerprint: vec![1; 8],
        key: vec![2; 32],
        gives: Some(wire::Gives { gives: Some(wire::gives::Gives::Owner(wire::gives::Owner {})) }),
        relay: Some(wire::machine_info::Relay { relay: None }),
        ..Default::default()
    };
    let why = unreadable(FromDaemon::MachineAdded(machine), 66);
    assert!(why.contains("the machine's relay is missing"), "{why}");

    let key = wire::KeyInfo { name: "studio".into(), fingerprint: vec![1; 7], key: vec![2; 32] };
    assert!(unreadable(FromDaemon::Key(key), 60).contains("7 bytes, not 8"));
}

#[test]
fn set_home_relay_and_custom_flag_round_trip_in_major_1() {
    use crate::ClientMsg;
    use crate::m1::{encode_client, encode_server};
    use crate::relay::{HomeRelay, RelayAsk};

    for relay in [Some("relay.example.org".into()), Some("off".into()), None] {
        let msg = ClientMsg::Relay(RelayAsk::SetHomeRelay { id: 12, relay });
        let frame = encode_client(0, &msg).expect("major 1 carries SetHomeRelay");
        assert!(matches!(decode_request(&frame).unwrap(), Request::Message { msg: got, .. } if got == msg));
    }

    for custom in [false, true] {
        let msg = ServerMsg::HomeRelay {
            relay: Ok(HomeRelay {
                relay: "relay.example.org".into(),
                address: "y1:k@relay.example.org".into(),
                custom,
            }),
        };
        let frame = encode_server(0, &msg).expect("major 1 carries HomeRelay");
        assert!(matches!(decode_told(&frame).unwrap(), Told::Message { msg: got, .. } if got == msg));
    }
}

#[test]
fn machine_is_sandbox_round_trips_in_major_1() {
    use crate::m1::encode_server;

    for is_sandbox in [false, true] {
        let machine = MachineInfo {
            name: "Mac Sandbox".into(),
            fingerprint: crate::Fingerprint([1; 8]),
            key: [2; 32],
            addresses: vec!["127.0.0.1:43210".into()],
            gives: crate::Gives::Owner,
            since: 42,
            refused: None,
            ssh: None,
            seen_ago: None,
            relay: None,
            let_in: Vec::new(),
            is_sandbox,
        };
        let msg = ServerMsg::Machines { id: 7, machines: vec![machine] };
        let frame = encode_server(0, &msg).expect("major 1 carries Machines");
        assert!(matches!(decode_told(&frame).unwrap(), Told::Message { msg: got, .. } if got == msg));
    }
}
