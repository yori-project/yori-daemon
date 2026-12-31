//! `trust.json` and `trust-aside.json` as 0.1.1 writes them: no frozen
//! copy holds these (their readers stay Yori's own). The bytes of 0.1.1's
//! writer for a store with every field filled were captured, and the live
//! reader reads the captured files to that store (while Yori reads 0.1.1's
//! trust store). The side file's writer is still 0.1.1's, so its bytes are
//! compared too (until it stops being 0.1.1's); `trust.json`'s now writes
//! the features the store requires, so its own are held in this release's
//! golden files (`golden/0.1.2/trust/`).

use super::golden;
use crate::fs::tests::Scratch;
use crate::key::PublicKey;
use crate::relay::RelayAddress;
use crate::secret::Secret;
use crate::trust::letters::KeptLetter;
use crate::trust::{
    Added, Device, GivenSession, Gives, Invite, Machine, MachineRelay, Member, Refused, SessionRole, Ssh, Trust,
    TrustLoad, TrustRole, aside, load, save, trust_file,
};
use yori_proto::keeping::{OrUnknown, OtherKeys};
use yori_proto::letter::Covers;
use yori_proto::relay::NoRelay;

#[test]
fn release_writes_the_trust_side_file() {
    let home = Scratch::new("legacy-trust");
    save(&home.0, &every_field()).expect("saving");
    golden().check(ASIDE_FILE, &std::fs::read(aside::aside_file(&home.0)).expect("trust-aside.json"));
}

#[test]
fn reads_the_trust_store_until_legacy_goes() {
    let home = Scratch::new("legacy-trust-read");
    let golden = golden();
    std::fs::write(trust_file(&home.0), golden.read(TRUST_FILE)).expect("writing trust.json");
    std::fs::write(aside::aside_file(&home.0), golden.read(ASIDE_FILE)).expect("writing trust-aside.json");
    let TrustLoad::Read(read) = load(&home.0) else { panic!("0.1.1's trust store isn't read") };
    assert_eq!(read, every_field(), "0.1.1's trust store is read otherwise");
}

const TRUST_FILE: &str = "trust/trust.json";
const ASIDE_FILE: &str = "trust/trust-aside.json";

pub(super) const LAPTOP: &str = "zf5zmbc4nxbynyuujcr5zqj4lhjzqk73zgi7rwuuwsgjqmxami7q";
const DESK: &str = "5g657z2i3ijyicq55kbpenl5fzf4oy7xxvhapen6ltkdscssri2q";
const KAI: &str = "fc6su576taivfnbvbqqzbietp2ikqcg6z3c2mbgkmpvggehsb3iq";
pub(super) const STUDIO: &str = "xscikr2a67egtyd7dedxjmu55wfzugchofcalnxfvgv62o735gda";
const LAB: &str = "c5krvmn2r3px5jxrl7gge7tgthy6oetqfjjy4iadba5dtcfuyiuq";

/// A session the store gives roles in.
const SESSION: u64 = 0x40f0_cef5_f46e_bf9d;

fn key(text: &str) -> PublicKey {
    PublicKey::parse(text).expect("a device key")
}

/// A store with every field filled somewhere, and each choice of an
/// enum made once.
fn every_field() -> Trust {
    Trust {
        devices: vec![
            Device {
                key: key(LAPTOP),
                name: "laptop".into(),
                added: OrUnknown::Known(Added::Pair),
                since: 1_764_000_000,
                last_seen: Some(1_764_000_050),
                through_relay: true,
                other: OtherKeys::default(),
            },
            Device {
                key: key(DESK),
                name: "desk".into(),
                added: OrUnknown::Known(Added::Ssh),
                since: 1_764_000_100,
                last_seen: None,
                through_relay: false,
                other: OtherKeys::default(),
            },
        ],
        members: vec![member()],
        machines: vec![studio(), lab()],
        invites: vec![invite()],
        decoys: Some(Secret::new("ce".repeat(32))),
        ..Trust::default()
    }
}

fn member() -> Member {
    Member {
        key: key(KAI),
        name: "kai".into(),
        since: 1_764_000_200,
        sessions: vec![
            SessionRole {
                session: SESSION,
                role: OrUnknown::Known(TrustRole::Viewer),
                invite: Some(0x8262_c1a3_ba38_4f28),
                since: 1,
                other: OtherKeys::default(),
            },
            SessionRole {
                session: 7,
                role: OrUnknown::Known(TrustRole::Editor),
                invite: None,
                since: 2,
                other: OtherKeys::default(),
            },
        ],
        through_relay: true,
        other: OtherKeys::default(),
    }
}

/// A machine with every field of one filled.
fn studio() -> Machine {
    let pinned = format!("203.0.113.7:8443#sha256:{}", "ab".repeat(32));
    Machine {
        key: key(STUDIO),
        name: "studio".into(),
        addresses: vec!["studio.example:4710".into()],
        gives: OrUnknown::Known(Gives::Sessions(vec![GivenSession {
            session: SESSION,
            name: "pair".into(),
            role: OrUnknown::Known(TrustRole::Editor),
            other: OtherKeys::default(),
        }])),
        since: 1_764_000_300,
        refused: Some(Refused {
            why: "this machine doesn't trust your key".into(),
            since: 1_764_000_350,
            other: OtherKeys::default(),
        }),
        ssh: Some(Ssh { address: "alice@studio.example".into(), port: Some(2222), other: OtherKeys::default() }),
        last_seen: Some(1_764_000_400),
        let_in: vec![letter(LAPTOP, Covers::Every, false), letter(STUDIO, Covers::Session(SESSION), true)],
        relay: Some(OrUnknown::Known(MachineRelay {
            at: RelayAddress::parse(&pinned).expect("a relay"),
            on: true,
            other: OtherKeys::default(),
        })),
        no_relay: None,
        told: vec!["192.0.2.7:4710".into()],
        is_sandbox: false,
        other: OtherKeys::default(),
    }
}

/// A machine with no relay, saying why, and nothing else it may leave out.
fn lab() -> Machine {
    Machine {
        key: key(LAB),
        name: "lab".into(),
        addresses: vec!["lab.example:4710".into()],
        gives: OrUnknown::Known(Gives::Owner),
        since: 1_764_000_500,
        refused: None,
        ssh: None,
        last_seen: None,
        let_in: Vec::new(),
        relay: None,
        no_relay: Some(OrUnknown::Known(NoRelay::Off)),
        told: Vec::new(),
        is_sandbox: false,
        other: OtherKeys::default(),
    }
}

fn invite() -> Invite {
    Invite {
        id: 0x8262_c1a3_ba38_4f28,
        session: SESSION,
        role: OrUnknown::Known(TrustRole::Viewer),
        expires: 4_102_444_800,
        uses: 1,
        code: Secret::new("da".repeat(32)),
        salt: "9b".repeat(16),
        tag: 60_916,
        failures: 1,
        anywhere: true,
        other: OtherKeys::default(),
    }
}

/// A letter as this release keeps it, from the device `device`.
fn letter(device: &str, covers: Covers, machine_itself: bool) -> KeptLetter {
    KeptLetter { device: key(device), covers: OrUnknown::Known(covers), machine_itself, other: OtherKeys::default() }
}
