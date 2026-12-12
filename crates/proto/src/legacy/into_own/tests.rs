//! Legacy's history entries as Yori's own where they leave a value out:
//! the machine's own socket (no fingerprint), nobody who did it, no exit
//! code, invite, role, caller, conversation or folder. Each stays out.

use crate::legacy::{self, history_format_1};

fn socket() -> legacy::Person {
    legacy::Person { name: "socket".into(), fingerprint: None, you: true }
}

fn own_socket() -> crate::Person {
    crate::Person { name: "socket".into(), fingerprint: None, you: true, this_device: false }
}

/// Each kind of entry that may leave a value out, leaving out all it may,
/// in format 2 and as Yori's own.
fn leaving_out() -> Vec<(legacy::Happened, crate::Happened)> {
    let (address, command) = (String::from("api/1"), String::from("make"));
    vec![
        (
            legacy::Happened::Joined { who: socket(), role: legacy::Role::Viewer, invite: None },
            crate::Happened::Joined { who: own_socket(), role: crate::Role::Viewer, invite: None },
        ),
        (
            legacy::Happened::Role { who: socket(), was: None, now: None, by: None },
            crate::Happened::Role { who: own_socket(), was: None, now: None, by: None },
        ),
        (
            legacy::Happened::InviteEnded { invite: 4, how: legacy::InviteEnd::Expired, by: None },
            crate::Happened::InviteEnded { invite: 4, how: crate::InviteEnd::Expired, by: None },
        ),
        (
            legacy::Happened::Control {
                terminal: 1,
                address: address.clone(),
                moved: legacy::ControlMove {
                    from: None,
                    to: None,
                    how: legacy::ControlHow::Lowered { by: None, owner: true },
                },
            },
            crate::Happened::Control {
                terminal: 1,
                address: address.clone(),
                moved: crate::ControlMove {
                    from: None,
                    to: None,
                    how: crate::ControlHow::Lowered { by: None, owner: true },
                },
            },
        ),
        (
            legacy::Happened::TerminalStarted {
                terminal: 1,
                address: address.clone(),
                by: None,
                command: command.clone(),
                conversation: None,
                folder: None,
            },
            crate::Happened::TerminalStarted {
                terminal: 1,
                address: address.clone(),
                by: None,
                command: command.clone(),
                conversation: None,
                folder: None,
            },
        ),
        (
            legacy::Happened::TerminalEnded { terminal: 1, address: address.clone(), code: None },
            crate::Happened::TerminalEnded { terminal: 1, address: address.clone(), code: None, by: None },
        ),
        (
            legacy::Happened::TerminalRemoved { terminal: 1, address: address.clone(), by: None },
            crate::Happened::TerminalRemoved { terminal: 1, address: address.clone(), by: None },
        ),
        (
            legacy::Happened::TypedInto {
                terminal: 1,
                address: address.clone(),
                by: socket(),
                from: None,
                from_address: None,
                times: 1,
                last: 2,
            },
            crate::Happened::TypedInto {
                terminal: 1,
                address,
                by: own_socket(),
                from: None,
                from_address: None,
                times: 1,
                last: 2,
            },
        ),
    ]
}

#[test]
fn a_format_2_entry_leaving_a_value_out_is_yoris_own_leaving_it_out() {
    for (what, own) in leaving_out() {
        let entry = crate::HistoryEntry::from(legacy::HistoryEntry { number: 1, at: 2, what });
        assert_eq!(entry, crate::HistoryEntry { number: 1, at: 2, what: own });
    }
}

#[test]
fn a_format_1_terminal_start_by_the_daemon_is_yoris_own_with_no_conversation_or_folder() {
    let what = history_format_1::Happened::TerminalStarted {
        terminal: 1,
        address: "api/1".into(),
        by: None,
        command: "make".into(),
    };
    let entry = crate::HistoryEntry::from(history_format_1::HistoryEntry { number: 1, at: 2, what });
    let own = crate::Happened::TerminalStarted {
        terminal: 1,
        address: "api/1".into(),
        by: None,
        command: "make".into(),
        conversation: None,
        folder: None,
    };
    assert_eq!(entry, crate::HistoryEntry { number: 1, at: 2, what: own });
}
