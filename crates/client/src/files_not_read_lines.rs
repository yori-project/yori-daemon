//! The files a daemon didn't read, in words: one sentence for each, said
//! alike by every client that shows them.

use yori_proto::{FileLeftAlone, FileSetAside, FilesNotRead, LeftAlone};

/// A line for each file the daemon left as it is, and why, and for each it
/// found damaged and set aside, and where its copy went: what each held is
/// lost to the daemon until someone acts on it. None when it read them all.
pub fn files_not_read_lines(files: &FilesNotRead) -> Vec<String> {
    let left = files
        .left_alone
        .iter()
        .map(|FileLeftAlone { kind, why }| format!("{kind} file left as it is: {}", left_why(why)));
    let set_aside = files.set_aside.iter().map(|FileSetAside { kind, copy }| match copy {
        Some(copy) => format!("{kind} file was damaged and set aside: its copy is at {copy}"),
        None => format!("{kind} file was damaged and couldn't be set aside: left as it is"),
    });
    left.chain(set_aside).collect()
}

/// Why the daemon left a file as it is. The client may be another release
/// than the daemon, so the daemon is named, never "this release".
fn left_why(why: &LeftAlone) -> String {
    match why {
        LeftAlone::NewerMajor(major) => format!("a later release wrote it (file major {major})"),
        LeftAlone::Lacks(features) => format!("it needs features the running daemon lacks: {}", features.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_left_as_it_is_or_set_aside_is_said_with_why_or_where_its_copy_went() {
        let files = FilesNotRead {
            left_alone: vec![
                FileLeftAlone { kind: "sessions".into(), why: LeftAlone::NewerMajor(2) },
                FileLeftAlone { kind: "trust".into(), why: LeftAlone::Lacks(vec!["expiring-devices".into()]) },
            ],
            set_aside: vec![
                FileSetAside { kind: "structure".into(), copy: Some("/h/state/structure.state.damaged".into()) },
                FileSetAside { kind: "sessions".into(), copy: None },
            ],
        };
        assert_eq!(
            files_not_read_lines(&files),
            [
                "sessions file left as it is: a later release wrote it (file major 2)",
                "trust file left as it is: it needs features the running daemon lacks: expiring-devices",
                "structure file was damaged and set aside: its copy is at /h/state/structure.state.damaged",
                "sessions file was damaged and couldn't be set aside: left as it is",
            ]
        );
        let none = FilesNotRead { left_alone: Vec::new(), set_aside: Vec::new() };
        assert!(files_not_read_lines(&none).is_empty(), "nothing said of none");
    }
}
