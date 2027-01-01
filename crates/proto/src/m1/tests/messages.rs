//! Every message major 1 carries, of every area, sampled with every
//! variant of every enum inside it: each goes each way, reads back as what
//! major 1 says of it, and holds its golden bytes (`client/<message>.bin`
//! and `daemon/<message>.bin`, its frames one after another, each its
//! length first), which every later release of the major must read alike:
//! in the folder of the release that added it ([`ADDED`]), else of the
//! major's first, and the samples a later release added inside it (a new
//! case of an enum it holds) in that release's folder ([`kept`]); an
//! event telling a change added later is parted out by change
//! (`daemon/Event-<change>.bin`, [`CHANGES_ADDED`]), since `Change`
//! cycles across earlier turns of its inner enums.

use super::{FIRST, golden_of};
use crate::capability::{
    AGENT_TOOLS_SINCE, APP_BRIDGE_SINCE, FILE_OPS_SINCE, FORK_CONVERSATION_SINCE, MIC_SINCE, SANDBOX_SINCE, SETUP_SINCE,
};
use crate::m1::areas;
use crate::m1::{Request, Told, decode_request, decode_told, encode_client, encode_server};
use crate::{ClientMsg, DaemonStatus, ServerMsg};
use yori_golden::{samples_of_variant, variant_names};

/// The channel a terminal's messages go on in these samples.
const CHANNEL: u16 = 3;

/// Each message added to the major after its first release, and the
/// release that added it.
const ADDED: [(&str, &str); 26] = [
    ("FilesNotRead", "0.1.3"),
    ("EndChecked", "0.1.4"),
    ("Forwarding", "0.1.7"),
    ("Ports", "0.1.7"),
    ("PortList", "0.1.7"),
    ("OpenInApp", AGENT_TOOLS_SINCE),
    ("WatchAppActions", AGENT_TOOLS_SINCE),
    ("OpenAsked", AGENT_TOOLS_SINCE),
    ("OpenedInApp", AGENT_TOOLS_SINCE),
    ("InputMode", "0.1.11"),
    ("UsageId", "0.1.29"),
    ("ForkConversation", FORK_CONVERSATION_SINCE),
    ("ForkCreated", FORK_CONVERSATION_SINCE),
    ("ForkUncertain", FORK_CONVERSATION_SINCE),
    ("AgentHandover", FORK_CONVERSATION_SINCE),
    ("Browser", "0.1.44"),
    ("MicStart", MIC_SINCE),
    ("MicStop", MIC_SINCE),
    ("MicAudio", MIC_SINCE),
    ("MicStarted", MIC_SINCE),
    ("MicStopped", MIC_SINCE),
    ("MicRecording", MIC_SINCE),
    ("FileOp", FILE_OPS_SINCE),
    ("Setup", SETUP_SINCE),
    ("AppBridge", APP_BRIDGE_SINCE),
    ("Sandbox", SANDBOX_SINCE),
];

/// Each change an event tells that was added to the major after its first
/// release, and the release that added it.
const CHANGES_ADDED: [(&str, &str); 1] = [("Ports", "0.1.7")];

/// The major's releases, oldest first, the one being built last.
const RELEASES: [&str; 15] = [
    FIRST,
    "0.1.3",
    "0.1.4",
    "0.1.7",
    "0.1.9",
    "0.1.11",
    "0.1.29",
    FORK_CONVERSATION_SINCE,
    AGENT_TOOLS_SINCE,
    "0.1.44",
    MIC_SINCE,
    FILE_OPS_SINCE,
    SETUP_SINCE,
    APP_BRIDGE_SINCE,
    SANDBOX_SINCE,
];

/// `frames`, a message's samples, held to the golden file `file` of each
/// release from the one that added the message on: each holds the samples
/// that release added (the message's own, then those of each case a later
/// release added inside it), after the earlier ones, which never change.
/// The frames they hold, one after another.
fn kept(added: &str, file: &str, frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let from = RELEASES.iter().position(|r| *r == added).expect("a release of the major");
    let (earlier, building) = RELEASES[from..].split_at(RELEASES.len() - from - 1);
    let mut held: Vec<Vec<u8>> = Vec::new();
    for release in earlier.iter().map(|r| golden_of(r)).filter(|g| g.has(file)) {
        held.extend(apart(&release.read(file)).into_iter().map(<[u8]>::to_vec));
    }
    assert!(frames.starts_with(&held), "{file}: a release's samples changed");
    if frames.len() > held.len() || held.is_empty() {
        let building = golden_of(building[0]);
        building.check(file, &in_a_row(&frames[held.len()..]));
        held.extend(apart(&building.read(file)).into_iter().map(<[u8]>::to_vec));
    }
    held
}

#[test]
fn every_request_major_1_carries_goes_each_way_and_holds_its_golden_bytes() {
    let mut carried = Vec::new();
    let sampled = variant_names::<ClientMsg>().iter().enumerate().map(|(number, &name)| {
        (name, samples_of_variant(number).into_iter().map(super::files::asked_within_a_second).collect::<Vec<_>>())
    });
    // Legacy must reject a fork in both directions, so serde cannot sample it.
    let fork = ClientMsg::ForkConversation { id: 9, terminal: crate::id_address(41), cols: 132, rows: 43, keep: true };
    let browser_reqs = vec![
        ClientMsg::Browser(crate::browser::BrowserClientMsg::HostRegister { id: 10, active: true }),
        ClientMsg::Browser(crate::browser::BrowserClientMsg::Call {
            id: 11,
            call: crate::browser::BrowserCall {
                session: 7,
                action: "cdp_open".into(),
                target: String::new(),
                params_json: "{}".into(),
            },
        }),
        ClientMsg::Browser(crate::browser::BrowserClientMsg::Respond {
            id: 12,
            call_id: 5,
            reply: crate::browser::BrowserReply { ok: true, result_json: "{}".into(), error: String::new() },
        }),
        ClientMsg::Browser(crate::browser::BrowserClientMsg::CdpConnect {
            id: 13,
            session: 7,
            path: "/devtools/browser/abc".into(),
        }),
        ClientMsg::Browser(crate::browser::BrowserClientMsg::CdpFrame {
            id: 0,
            cdp_id: 3,
            payload: r#"{"id":1,"method":"Browser.getVersion"}"#.into(),
        }),
        ClientMsg::Browser(crate::browser::BrowserClientMsg::CdpClose { id: 0, cdp_id: 3, reason: "done".into() }),
    ];
    for (name, samples) in sampled.chain([
        ("WatchAppActions", vec![ClientMsg::WatchAppActions { id: 8 }]),
        ("Setup", super::setup_samples::requests()),
        ("Sandbox", super::sandbox_samples::requests()),
        ("OpenInApp", opens().map(|ask| ClientMsg::OpenInApp { id: 9, ask }).collect()),
        ("ForkConversation", vec![fork]),
        ("AgentHandover", super::agent_handover_samples::requests()),
        ("Browser", browser_reqs),
        (
            "AppBridge",
            vec![
                ClientMsg::AppBridge(crate::app_bridge::AppBridgeClientMsg::Register { id: 10, active: true }),
                ClientMsg::AppBridge(crate::app_bridge::AppBridgeClientMsg::Call {
                    id: 11,
                    call: crate::app_bridge::AppCall {
                        session: 7,
                        command: "layout.list".into(),
                        params_json: "{}".into(),
                    },
                }),
                ClientMsg::AppBridge(crate::app_bridge::AppBridgeClientMsg::Respond {
                    id: 12,
                    call_id: 5,
                    reply: crate::app_bridge::AppReply { ok: true, result_json: "{}".into(), error: String::new() },
                }),
            ],
        ),
        ("MicStart", vec![ClientMsg::MicStart { id: 9, start: crate::mic::MicStart::default() }]),
        ("MicStop", vec![ClientMsg::MicStop { id: 9 }]),
        (
            "MicAudio",
            vec![ClientMsg::MicAudio(crate::mic::MicAudio {
                stream_id: 42,
                seq: 7,
                payload: bytes::Bytes::from_static(b"opus"),
            })],
        ),
        (
            "FileOp",
            vec![
                ClientMsg::FileOp(crate::file_ops::FileOpAsk::CreateFile { id: 9, path: "a.txt".into() }),
                ClientMsg::FileOp(crate::file_ops::FileOpAsk::CreateFolder {
                    id: 9,
                    path: "dir".into(),
                    parents: true,
                }),
                ClientMsg::FileOp(crate::file_ops::FileOpAsk::RenamePath { id: 9, from: "a".into(), to: "b".into() }),
                ClientMsg::FileOp(crate::file_ops::FileOpAsk::DeletePath { id: 9, path: "b".into(), recursive: true }),
                ClientMsg::FileOp(crate::file_ops::FileOpAsk::ReadFile { id: 9, path: "img.png".into(), max_bytes: 0 }),
                ClientMsg::FileOp(crate::file_ops::FileOpAsk::WriteFileNew { id: 9, path: "new.bin".into(), size: 12 }),
            ],
        ),
    ]) {
        let frames: Vec<Vec<u8>> =
            samples.iter().filter_map(|msg| encode_client(channel(msg.is_request()), msg)).collect();
        if frames.is_empty() {
            continue;
        }
        assert_eq!(frames.len(), samples.len(), "{name}: major 1 carries only some");
        for (added, file, samples) in client_parts_of(name, samples) {
            let frames: Vec<Vec<u8>> =
                samples.iter().filter_map(|msg| encode_client(channel(msg.is_request()), msg)).collect();
            assert_eq!(frames.len(), samples.len(), "{file}: major 1 carries only some");
            let read: Vec<ClientMsg> = kept(added, &file, &frames).iter().map(|frame| asked(&file, frame)).collect();
            assert_eq!(read, samples, "{file}: read otherwise");
        }
        carried.push(name);
    }
    assert_eq!(sorted(carried), sorted(areas::carried().0));
}

#[test]
fn every_message_to_a_client_major_1_carries_goes_each_way_and_holds_its_golden_bytes() {
    let mut carried = Vec::new();
    let sampled = variant_names::<ServerMsg>().iter().enumerate().map(|(number, &name)| {
        (name, samples_of_variant(number).into_iter().map(super::files::told_within_a_second).collect::<Vec<_>>())
    });
    let added = [
        ("Setup", super::setup_samples::told()),
        ("Sandbox", super::sandbox_samples::told()),
        ("OpenedInApp", vec![ServerMsg::OpenedInApp { id: 9, delivered_to: 2 }]),
        (
            "OpenAsked",
            opens()
                .map(|target| ServerMsg::OpenAsked(crate::agent_tools::OpenAsked { terminal_id: Some(7), target }))
                .collect(),
        ),
        ("AgentHandover", super::agent_handover_samples::replies()),
        ("ForkCreated", vec![ServerMsg::ForkCreated { id: 9, session: 21, terminal: 22 }]),
        ("ForkUncertain", vec![ServerMsg::ForkUncertain { id: 9 }]),
        (
            "Browser",
            vec![
                ServerMsg::Browser(crate::browser::BrowserServerMsg::Reply {
                    id: 11,
                    reply: crate::browser::BrowserReply { ok: true, result_json: "{}".into(), error: String::new() },
                }),
                ServerMsg::Browser(crate::browser::BrowserServerMsg::Ask(crate::browser::BrowserAsk {
                    call_id: 5,
                    session: 7,
                    caller_terminal: "work/1".into(),
                    action: "cdp_open".into(),
                    target: String::new(),
                    params_json: "{}".into(),
                })),
                ServerMsg::Browser(crate::browser::BrowserServerMsg::CdpConnected { id: 13, cdp_id: 3 }),
                ServerMsg::Browser(crate::browser::BrowserServerMsg::CdpOpen(crate::browser::BrowserCdpOpen {
                    cdp_id: 3,
                    session: 7,
                    caller_terminal: "work/1".into(),
                    path: "/devtools/browser/abc".into(),
                })),
                ServerMsg::Browser(crate::browser::BrowserServerMsg::CdpFrame {
                    cdp_id: 3,
                    payload: r#"{"id":1,"result":{}}"#.into(),
                }),
                ServerMsg::Browser(crate::browser::BrowserServerMsg::CdpClose { cdp_id: 3, reason: "done".into() }),
            ],
        ),
        (
            "AppBridge",
            vec![
                ServerMsg::AppBridge(crate::app_bridge::AppBridgeServerMsg::Reply {
                    id: 11,
                    reply: crate::app_bridge::AppReply { ok: true, result_json: "{}".into(), error: String::new() },
                }),
                ServerMsg::AppBridge(crate::app_bridge::AppBridgeServerMsg::Ask(crate::app_bridge::AppAsk {
                    call_id: 5,
                    session: 7,
                    terminal_id: Some(9),
                    caller_terminal: "work/1".into(),
                    command: "layout.list".into(),
                    params_json: "{}".into(),
                })),
            ],
        ),
        (
            "MicStarted",
            vec![ServerMsg::MicStarted {
                id: 9,
                started: crate::mic::MicStarted {
                    stream_id: 42,
                    token: [7u8; crate::mic::MIC_TOKEN_LEN],
                    control_generation: 3,
                    alsa_pulse_plugin: true,
                    shared_machine_editors: false,
                },
            }],
        ),
        (
            "MicStopped",
            vec![
                ServerMsg::MicStopped { reason: crate::mic::MicStopReason::ControlMoved },
                ServerMsg::MicStopped { reason: crate::mic::MicStopReason::RoleChanged },
                ServerMsg::MicStopped { reason: crate::mic::MicStopReason::TakenOver },
                ServerMsg::MicStopped { reason: crate::mic::MicStopReason::TerminalEnded },
                ServerMsg::MicStopped { reason: crate::mic::MicStopReason::HelperUnavailable },
                ServerMsg::MicStopped { reason: crate::mic::MicStopReason::StreamLost },
            ],
        ),
        (
            "MicRecording",
            vec![ServerMsg::MicRecording { recording: true }, ServerMsg::MicRecording { recording: false }],
        ),
        (
            "FileOp",
            vec![
                ServerMsg::FileOp(crate::file_ops::FileOpTold::CreatedFile {
                    id: 9,
                    file: crate::FileInfo {
                        path: "/home/kai/a.txt".into(),
                        size: 0,
                        modified: crate::Modified { secs: 1_730_800_000, nanos: 0 },
                        mode: 0o644,
                        inode: 1,
                        changed: crate::Modified { secs: 1_730_800_000, nanos: 0 },
                    },
                }),
                ServerMsg::FileOp(crate::file_ops::FileOpTold::CreatedFolder { id: 9, path: "/home/kai/dir".into() }),
                ServerMsg::FileOp(crate::file_ops::FileOpTold::RenamedPath { id: 9, path: "/home/kai/b".into() }),
            ],
        ),
    ];
    for (name, samples) in sampled.chain(added) {
        if samples.iter().all(|msg| encode_server(channel(msg.id().is_some()), msg).is_none()) {
            continue;
        }
        for (added, file, samples) in parts_of(name, samples) {
            let frames: Vec<Vec<u8>> =
                samples.iter().filter_map(|msg| encode_server(channel(msg.id().is_some()), msg)).collect();
            assert_eq!(frames.len(), samples.len(), "{file}: major 1 carries only some");
            let read: Vec<ServerMsg> = kept(added, &file, &frames).iter().map(|frame| told(&file, frame)).collect();
            let said: Vec<ServerMsg> = samples.into_iter().map(as_major_1_says).collect();
            assert_eq!(read, said, "{file}: read otherwise");
        }
        carried.push(name);
    }
    assert_eq!(sorted(carried), sorted(areas::carried().1));
}

/// An event whose change is a case this release doesn't know (a later
/// release's), or none at all (as one no area of major 1 carries is said),
/// is one its client can't read, on its seq: it subscribes again.
#[test]
fn an_event_of_a_change_this_release_doesnt_know_or_unset_is_read_as_unread() {
    // `Change`'s field 900, a varint: a case no release has.
    let later = [0xa0, 0x38, 0x01];
    for change in [&later[..], &[]] {
        // `Event { seq: 3, change }`, then the envelope's `event` (field 12).
        let event = [&[0x08, 3, 0x12, change.len() as u8][..], change].concat();
        let frame = [&[0x62, event.len() as u8][..], &event].concat();
        assert!(matches!(decode_told(&frame), Ok(Told::ChangeUnread { seq: 3, .. })), "{change:?}");
    }
}

/// The release that added message `name`.
fn release_of(name: &str) -> &'static str {
    ADDED.iter().find(|(added, _)| *added == name).map_or(FIRST, |(_, release)| release)
}

/// The golden file parts of client message `name`: one file for most, or
/// `Relay` parted by the asks added after the major's first release.
fn client_parts_of(name: &str, samples: Vec<ClientMsg>) -> Vec<(&'static str, String, Vec<ClientMsg>)> {
    if name != "Relay" {
        return vec![(release_of(name), format!("client/{name}.bin"), samples)];
    }
    let is_set_home = |msg: &ClientMsg| matches!(msg, ClientMsg::Relay(crate::relay::RelayAsk::SetHomeRelay { .. }));
    let (later, first): (Vec<ClientMsg>, Vec<ClientMsg>) = samples.into_iter().partition(is_set_home);
    vec![(FIRST, "client/Relay.bin".to_string(), first), ("0.1.9", "client/Relay-SetHomeRelay.bin".to_string(), later)]
}

/// The golden file parts of daemon message `name`: one file for most, or
/// an event parted by the release that added each change.
fn parts_of(name: &str, samples: Vec<ServerMsg>) -> Vec<(&'static str, String, Vec<ServerMsg>)> {
    if name != "Event" {
        return vec![(release_of(name), format!("daemon/{name}.bin"), samples)];
    }
    let added = |msg: &ServerMsg| match msg {
        ServerMsg::Event { change, .. } => {
            let change = format!("{change:?}");
            CHANGES_ADDED.iter().find(|(added, _)| change.split([' ', '(', '{']).next() == Some(*added)).copied()
        }
        _ => None,
    };
    let (later, first): (Vec<ServerMsg>, Vec<ServerMsg>) = samples.into_iter().partition(|msg| added(msg).is_some());
    let mut parts = vec![(FIRST, "daemon/Event.bin".to_string(), first)];
    for (change, release) in CHANGES_ADDED {
        let told: Vec<ServerMsg> =
            later.iter().filter(|msg| added(msg).is_some_and(|(c, _)| c == change)).cloned().collect();
        parts.push((release, format!("daemon/Event-{change}.bin"), told));
    }
    parts
}

fn sorted(mut names: Vec<&str>) -> Vec<&str> {
    names.sort_unstable();
    names
}

fn channel(on_channel_0: bool) -> u16 {
    if on_channel_0 { 0 } else { CHANNEL }
}

fn asked(file: &str, frame: &[u8]) -> ClientMsg {
    match decode_request(frame) {
        Ok(Request::Message { msg, .. }) => msg,
        other => panic!("{file}: read as {other:?}"),
    }
}

fn told(file: &str, frame: &[u8]) -> ServerMsg {
    match decode_told(frame) {
        Ok(Told::Message { msg, .. }) => msg,
        other => panic!("{file}: read as {other:?}"),
    }
}

/// `msg` as major 1 says it: without legacy's numbers of a build, a
/// build's version its release alone, and a terminal's id always told.
fn as_major_1_says(msg: ServerMsg) -> ServerMsg {
    match msg {
        ServerMsg::Status { id, status, limits } => ServerMsg::Status { id, status: as_status_says(status), limits },
        ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id } => {
            ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id: Some(terminal_id.unwrap_or(0)) }
        }
        other => super::files::as_major_1_says(super::access::as_major_1_says(other)),
    }
}

fn as_status_says(status: DaemonStatus) -> DaemonStatus {
    let holders = status.holders.into_iter().map(|h| crate::HolderInfo { generation: 0, revision: 0, ..h }).collect();
    DaemonStatus { holders, ..status }
}

/// `frames` one after another, each its length (four bytes, big-endian)
/// first.
pub(super) fn in_a_row(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for frame in frames {
        bytes.extend(u32::try_from(frame.len()).unwrap().to_be_bytes());
        bytes.extend(frame);
    }
    bytes
}

/// The frames of `in_a_row`'s bytes.
pub(super) fn apart(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    while let Some((length, rest)) = bytes.split_first_chunk::<4>() {
        let (frame, after) = rest.split_at(u32::from_be_bytes(*length) as usize);
        frames.push(frame);
        bytes = after;
    }
    frames
}

fn opens() -> impl Iterator<Item = crate::agent_tools::OpenInApp> {
    use crate::agent_tools::*;
    [
        OpenInApp::File(OpenFile {
            path: "/src/file".into(),
            line: Some(2),
            end_line: Some(4),
            column: Some(1),
            placement: OpenPlacement::Split,
            focus: Some(false),
        }),
        OpenInApp::Changes(OpenChanges {
            folder: "/src".into(),
            file: Some("/src/file".into()),
            placement: OpenPlacement::Tab,
            focus: Some(true),
        }),
        OpenInApp::Changes(OpenChanges { folder: "/src".into(), ..Default::default() }),
    ]
    .into_iter()
}
