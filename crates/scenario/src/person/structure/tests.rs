//! Tests of writing a layout as the story reads it.

use super::*;
use yori_proto::{Part, Structure, Tab, TerminalInfo, TerminalState};

fn terminal(id: u64, number: u32) -> TerminalInfo {
    TerminalInfo {
        id,
        number,
        name: None,
        command: "sh".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
        ports: Vec::new(),
        mic_ready: false,
    }
}

#[test]
fn a_layout_is_written_as_the_story_reads_it() {
    let pane = |id, terminal| Part::Pane { id, terminal };
    let split = |id, axis| Part::Split { id, axis, ratio: 5000 };
    let s = SessionInfo {
        id: 1,
        name: "api".into(),
        members: vec![],
        terminals: (1..=4).map(|n| terminal(100 + u64::from(n), n)).collect(),
        structure: Structure {
            tabs: vec![
                Tab {
                    id: 1,
                    parts: vec![split(2, Axis::Right), pane(3, 101), split(4, Axis::Down), pane(5, 102), pane(6, 103)],
                },
                Tab { id: 7, parts: vec![pane(8, 104)] },
            ],
            read_only: None,
            kept_unseen: 0,
        },
        role: None,
        shared: false,
    };
    assert_eq!(layout_of(&s), "[api/1 | (api/2 / api/3)] [api/4]");
    assert_eq!(pane_of(&s, "api/3"), Some(6));
    assert_eq!(pane_of(&s, "api/9"), None);
}
