//! The structure file held to golden bytes:
//!
//! - **0.1.1's** (`golden/0.1.1/structure/`): the frozen format-1 file
//!   holds its golden bytes; this build reads each to what the reader of
//!   0.1.1 read it as, field by field (its `Debug`, kept beside it, so two
//!   swapped fields of one type are caught: captured by running 0.1.1's
//!   reader, unchanged in this repository since the tag `v0.1.1`, on each
//!   golden file before this build changed it, not by the released
//!   crate); and a daemon starting on one writes it at this release's file
//!   major before it answers anyone. These stay while a daemon reads
//!   0.1.1's files.
//! - **This file major's** (`golden/0.1.2/structure/`): this build writes
//!   each example as its golden file and reads each golden file to its
//!   example. Every later release of the major reads them.

use super::super::body::{FilePins, KeptPins, KeptTabs, SessionTabs, StructureFile};
use super::super::{FORMAT, Loaded, file, format_1, load, save};
use crate::golden::put;
use crate::worktrees::scratch::Scratch;
use crate::{Config, Daemon, Launch, version};
use std::path::Path;
use yori_golden::{GoldenFolder, samples};
use yori_proto::legacy::structure as legacy;
use yori_proto::structure::RATIO_EVEN;
use yori_proto::{Axis, Part, Pin, Pinned, Tab};

/// The structure files' folder, in each release's golden files.
const FOLDER: &str = "structure";

#[test]
fn legacy_holds_the_structure_files_of_0_1_1() {
    let golden = crate::golden::folder();
    let samples = samples::<format_1::File>();
    for (number, sample) in (1..).zip(&samples) {
        let mut bytes = format_1::FORMAT.to_be_bytes().to_vec();
        bytes.extend(postcard::to_stdvec(sample).unwrap());
        assert_eq!(bytes, golden.read(&golden_file(number)), "{}: legacy encodes otherwise", golden_file(number));
    }
    let files = golden.names(FOLDER).into_iter().filter(|name| name.ends_with(".state")).count();
    assert_eq!(files, samples.len(), "golden files without a sample");
}

#[test]
fn reads_structure_state_until_legacy_goes() {
    for number in 1..=samples::<format_1::File>().len() {
        let home = home();
        put(&golden_file(number), &file(home.path()));
        assert!(matches!(load(home.path()).unwrap(), Loaded::Legacy(_)), "{number}: not read as 0.1.1's");
        let own = format_1::decode(&crate::golden::folder().read(&golden_file(number))[4..]).unwrap();
        let shown = format!("{:#?}\n{:#?}\n", own.sessions, own.pins);
        crate::golden::folder().check(&format!("{FOLDER}/structure-{number}.debug"), shown.as_bytes());
    }
}

/// 0.1.1's golden files hold no tab that is one tree, so each is left out
/// with its session, and no session's tabs wait for the daemon to settle:
/// the only write before it answers is the one this checks for.
#[tokio::test]
async fn a_daemon_starting_on_0_1_1s_structure_writes_it_at_its_file_major_before_answering() {
    for number in 1..=samples::<format_1::File>().len() {
        let home = home();
        put(&golden_file(number), &file(home.path()));
        let converted = format_1::read(&crate::golden::folder().read(&golden_file(number))[4..]).unwrap();
        assert!(converted.file.sessions.is_empty(), "{number}: {:?}", converted.file.sessions);
        let d = started(home.path()).await;
        // Started, and nothing answered yet: written already.
        let written = std::fs::read(file(home.path())).unwrap();
        assert_eq!(written[..4], FORMAT.to_be_bytes(), "{number}: still at 0.1.1's number");
        let Loaded::Read(read) = load(home.path()).unwrap() else { panic!("{number}: not read at {FORMAT}") };
        assert_eq!(read.file, converted.file, "{number}");
        d.stop_writing();
    }
}

#[test]
fn a_0_1_1_file_is_read_as_yori_s_own() {
    let folder = |id, path: &str| legacy::Pin { id, path: path.into() };
    let group = vec![folder(3, "/src/web"), folder(4, "/src/docs")];
    let split = |id, axis, ratio| legacy::Part::Split { id, axis, ratio };
    let pane = |id, terminal| legacy::Part::Pane { id, terminal };
    let nested = vec![
        split(201, legacy::Axis::Right, 2500),
        pane(202, 5),
        split(203, legacy::Axis::Down, RATIO_EVEN),
        pane(204, 2),
        pane(205, 3),
    ];
    let legacy = format_1::File {
        sessions: vec![
            (7, vec![legacy::Tab { id: 100, parts: vec![pane(101, 1)] }, legacy::Tab { id: 200, parts: nested }]),
            (8, vec![legacy::Tab { id: 300, parts: vec![pane(301, 4)] }]),
        ],
        pins: vec![
            legacy::Pinned::Pin(folder(1, "/src/api")),
            legacy::Pinned::Group { id: 2, name: "work".into(), pins: group },
        ],
    };
    let read = format_1::read(&postcard::to_stdvec(&legacy).unwrap()).unwrap();
    assert_eq!(read.file, examples()[1]);
    assert!(read.unseen.is_empty(), "{:?}", read.unseen);
}

#[test]
fn release_writes_structure_state() {
    for (number, example) in (1..).zip(examples()) {
        let home = home();
        save(home.path(), &example, None).unwrap();
        let written = std::fs::read(file(home.path())).unwrap();
        this_major().check(&golden_file(number), &written);
    }
}

#[test]
fn reads_structure_state_of_its_file_major() {
    let examples = examples();
    for (number, example) in (1..).zip(&examples) {
        let home = home();
        std::fs::write(file(home.path()), this_major().read(&golden_file(number))).unwrap();
        let Loaded::Read(read) = load(home.path()).unwrap() else { panic!("{number}: not read") };
        assert_eq!(&read.file, example, "{}: read otherwise", golden_file(number));
        assert_eq!((read.kept.not_understood(), read.unseen.len()), (0, 0), "{number}: {:?}", read.unseen);
    }
    assert_eq!(this_major().names(FOLDER).len(), examples.len(), "golden files without an example");
}

/// The examples this file major's golden files hold: none kept yet, and
/// every kind of part and pinned item.
fn examples() -> Vec<StructureFile> {
    let split = |id, axis, ratio| Part::Split { id, axis, ratio };
    let nested = vec![
        split(201, Axis::Right, 2500),
        pane(202, 5),
        split(203, Axis::Down, RATIO_EVEN),
        pane(204, 2),
        pane(205, 3),
    ];
    let shown = |tabs| SessionTabs { shown: tabs, kept: KeptTabs::default() };
    let sessions = vec![
        (7, shown(vec![Tab { id: 100, parts: vec![pane(101, 1)] }, Tab { id: 200, parts: nested }])),
        (8, shown(vec![Tab { id: 300, parts: vec![pane(301, 4)] }])),
    ];
    let group = vec![Pin { id: 3, path: "/src/web".into() }, Pin { id: 4, path: "/src/docs".into() }];
    let pins = vec![
        Pinned::Pin(Pin { id: 1, path: "/src/api".into() }),
        Pinned::Group { id: 2, name: "work".into(), pins: group },
    ];
    vec![
        StructureFile::default(),
        StructureFile {
            sessions,
            pins: FilePins { shown: pins, kept: KeptPins::default() },
            ..StructureFile::default()
        },
    ]
}

fn pane(id: u64, terminal: u64) -> Part {
    Part::Pane { id, terminal }
}

/// The golden file of the `number`th sample or example, in either folder.
fn golden_file(number: usize) -> String {
    format!("{FOLDER}/structure-{number}.state")
}

/// This file major's golden files, from its first release.
fn this_major() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2"))
}

/// A scratch home with its `state/`, as a daemon makes it when it starts.
fn home() -> Scratch {
    let home = Scratch::new();
    crate::state::make_dir(home.path()).unwrap();
    home
}

/// An in-process daemon started in `home`.
pub(super) async fn started(home: &Path) -> std::sync::Arc<Daemon> {
    let mut config =
        Config::new(Some(home.to_path_buf()), None, version::info("structure"), Launch::InProcess, Vec::new());
    config.any_port = true;
    Daemon::start(config).await.unwrap()
}
