//! What a daemon lists, with every field said: an invite and a machine
//! this home dials, for the frames' tests.

pub fn invite() -> yori_proto::InviteInfo {
    yori_proto::InviteInfo {
        id: u64::MAX,
        session: 1,
        session_name: Some("pair".into()),
        role: yori_proto::Role::Viewer,
        expires: 1_730_800_600,
        uses: 1,
        failures: 2,
        waiting: true,
        expires_in: Some(599),
        anywhere: Some("y1:key@relay.example.org:8443".into()),
    }
}

pub fn machine(gives: yori_proto::Gives) -> yori_proto::MachineInfo {
    yori_proto::MachineInfo {
        name: "studio".into(),
        fingerprint: yori_proto::Fingerprint([6; 8]),
        key: [7; 32],
        addresses: vec!["dev".into(), "[::1]:4710".into()],
        gives,
        since: 3,
        refused: Some(yori_proto::MachineRefused { why: "this machine doesn't trust your key".into(), since: 4 }),
        ssh: Some(yori_proto::SshAddress { address: "alice@studio".into(), port: None }),
        seen_ago: Some(172_800),
        relay: Some(Ok(yori_proto::relay::MachineRelay {
            relay: "relay.example.org".into(),
            on: false,
            relay_only: false,
        })),
        let_in: vec![yori_proto::letter::Letter {
            device: [8; 32],
            covers: yori_proto::letter::Covers::Session(9),
            machine_itself: false,
        }],
        is_sandbox: false,
    }
}
