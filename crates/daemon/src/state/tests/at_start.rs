//! A daemon that starts on legacy's state files writes each in its file
//! major before it answers anyone: with only the writes it waits for, so
//! none written behind a change can make up for one it doesn't wait for.

use super::*;
use crate::config::{Config, Launch};

/// The exited terminal the sessions file lists, whose last screen legacy
/// kept: the golden file's.
const EXITED: u64 = 7;

/// The holder of the terminal legacy's restart file saved, which listens
/// and can't be reached, so its terminal is unreachable and its screen
/// kept in that file.
const UNREACHABLE_HOLDER: &str = "4242.sock";

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_starting_on_legacys_files_writes_each_in_its_file_major_before_it_answers() {
    let home = scratch();
    write_legacy(&sessions_file(&home), 15, &v15_sessions::SessionsFile { sessions: vec![exited_session()] });
    write_legacy(&terminals_file(&home), 15, &v15_terminals::Terminals::default());
    write_legacy(&restart_file(&home), 15, &restart_of_an_unreachable_terminal());
    std::fs::create_dir_all(screens_dir(&home)).unwrap();
    crate::golden::put(&format!("screen/{EXITED:016x}.screen"), &screen_file(&home, EXITED));
    let _holder = unreachable_holder(&home);
    let mut config =
        Config::new(Some(home.clone()), None, crate::version::info("legacy"), Launch::InProcess, Vec::new());
    config.only_awaited_writes = true;
    let d = crate::Daemon::start(config).await.unwrap();
    // Nothing waited for: the files are as `start` left them.
    for path in [sessions_file(&home), terminals_file(&home), restart_file(&home), screen_file(&home, EXITED)] {
        let number = u32::from_be_bytes(std::fs::read(&path).unwrap()[..4].try_into().unwrap());
        assert_eq!(number, FILE_MAJOR, "{}", path.display());
    }
    let read = read_value(load_sessions(&home));
    assert!(read.sessions.iter().any(|s| s.id == 42 && s.terminals.len() == 1), "{read:?}");
    let screens = read_value(load_restart(&home)).screens;
    assert_eq!(screens.iter().map(|s| (s.instance, s.terminal)).collect::<Vec<_>>(), [(77, 1)], "kept for its holder");
    d.stop_writing();
    std::fs::remove_dir_all(&home).unwrap();
}

/// Session `api`, with one exited terminal.
fn exited_session() -> v15_sessions::SessionRecord {
    let entry = v15_sessions::TerminalEntry {
        id: EXITED,
        number: 1,
        name: None,
        command: "sh".into(),
        keep: false,
        folder: None,
        ended: Some(v15_sessions::ExitedEntry { code: Some(0), order: 1, cols: 80, rows: 24, approximate: false }),
        pending: false,
        started_by: Some(v15_sessions::Starter::ThisMachine),
        started_name: None,
        parent: None,
        outlive: false,
        conversation: None,
    };
    v15_sessions::SessionRecord { id: 42, name: "api".into(), terminals: vec![entry] }
}

/// Legacy's restart file holding one screen, of terminal 1 of holder 77
/// on [`UNREACHABLE_HOLDER`].
fn restart_of_an_unreachable_terminal() -> v15::Restart {
    let mut restart = legacy_restart();
    restart.events = None;
    restart.screens[0].screen = v15::SavedImage::Redraw(b"\x1b[H\x1b[2Jbuilding".to_vec());
    restart.screens[0].socket = Some(UNREACHABLE_HOLDER.into());
    restart
}

/// A holder that listens but can't be reached: its socket lets nobody
/// connect.
fn unreachable_holder(home: &Path) -> std::os::unix::net::UnixListener {
    use std::os::unix::fs::PermissionsExt as _;
    let holders = crate::holder::dir(home);
    std::fs::create_dir_all(&holders).unwrap();
    let path = holders.join(UNREACHABLE_HOLDER);
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    listener
}
