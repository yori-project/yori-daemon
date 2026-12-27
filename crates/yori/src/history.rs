//! `yori history`: a session's history, as its
//! machine keeps it, one line per entry, the same lines as the app's
//! history tab (the client crate words both: `yori_client::history::words`);
//! `--json`, one object per entry, is the export. `--ended` lists the
//! sessions removed whose history is still kept, or reads one of them.
//! Built on the client crate, as the app is (D27); the daemon decides who
//! may read it (an owner of its machine).

use crate::machines::Target;
use anyhow::{Result, bail};
use yori_client::history::words;
use yori_client::{ControlHow, Happened, HistoryEntry, InviteEnd, Person, Role, SessionId};

/// The most entries asked for at once (the daemon's bound).
const PAGE: u32 = 500;

/// `yori history [<session>] [--ended] [--json] [--on <machine>]`.
pub async fn run(
    target: Target,
    session: Option<String>,
    ended: bool,
    json: bool,
    dials: &yori_client::Dials,
) -> Result<()> {
    let client = crate::attach::client_of(&target, dials).await?;
    match (session, ended) {
        (None, true) => list_ended(&client, json).await,
        (None, false) => {
            bail!("say which session: `yori history <session>` (or `yori history --ended` for those that ended)")
        }
        (Some(name), ended) => {
            let session = if ended { ended_named(&client, &name).await? } else { SessionId::new(&name) };
            let mut entries: Vec<HistoryEntry> = Vec::new();
            let mut before = None;
            loop {
                let page = client.session_history(&session, before, PAGE).await?;
                before = page.entries.first().map(|e| e.number);
                let more = page.more && before.is_some();
                entries.splice(0..0, page.entries);
                if !more {
                    break;
                }
            }
            for e in &entries {
                if json {
                    println!("{}", entry_json(e, &name));
                } else {
                    println!("{}", words::printed(e));
                }
            }
            if entries.is_empty() && !json {
                println!("nothing is recorded in {name}'s history yet");
            }
            Ok(())
        }
    }
}

/// The ended session `name` names: its id (`#…`), or its name when one
/// ended session has it.
async fn ended_named(client: &yori_client::Client, name: &str) -> Result<SessionId> {
    if name.starts_with('#') {
        return Ok(SessionId::new(name));
    }
    let ended = client.ended_sessions().await?;
    let called: Vec<_> = ended.iter().filter(|s| s.name == name).collect();
    match called.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => bail!("no ended session called {name:?} has a history kept (`yori history --ended` lists them)"),
        several => {
            let ids: Vec<String> = several.iter().map(|s| s.id.to_string()).collect();
            bail!("{} ended sessions were called {name:?}: say which by its id ({})", several.len(), ids.join(", "))
        }
    }
}

/// `yori history --ended`: the sessions removed whose history is kept.
async fn list_ended(client: &yori_client::Client, json: bool) -> Result<()> {
    let ended = client.ended_sessions().await?;
    for s in &ended {
        if json {
            let o =
                serde_json::json!({ "id": s.id.to_string(), "name": s.name, "ended": s.ended, "entries": s.entries });
            println!("{o}");
        } else {
            let when = words::Local::of(s.ended).stamp();
            println!("{}  {}  ended {when}  {} entries", s.id, yori_client::peer_text(&s.name), s.entries);
        }
    }
    if ended.is_empty() && !json {
        println!("no ended session's history is kept");
    }
    Ok(())
}

fn person(p: &Person) -> serde_json::Value {
    serde_json::json!({ "name": p.name, "fingerprint": p.fingerprint.map(|f| f.hex()), "you": p.is_you })
}

fn opt_person(p: &Option<Person>) -> serde_json::Value {
    p.as_ref().map_or(serde_json::Value::Null, person)
}

/// A role as `--json` and people read it.
pub(crate) fn role(r: Role) -> &'static str {
    match r {
        Role::Viewer => "viewer",
        Role::Editor => "editor",
        Role::Owner => "owner",
    }
}

fn opt_role(r: &Option<Role>) -> serde_json::Value {
    r.map_or(serde_json::Value::Null, |r| role(r).into())
}

/// One entry as the export says it: its number, time (milliseconds since
/// 1970), session, `kind` and the values of that kind, and its line.
fn entry_json(e: &HistoryEntry, session: &str) -> serde_json::Value {
    let mut o = match &e.what {
        Happened::Joined { .. }
        | Happened::Left { .. }
        | Happened::Role { .. }
        | Happened::InviteMade { .. }
        | Happened::InviteUsed { .. }
        | Happened::InviteEnded { .. }
        | Happened::Dropped { .. }
        | Happened::TypingDropped { .. }
        | Happened::SessionEnded => session_entry_json(&e.what),
        other => terminal_entry_json(other),
    };
    o["number"] = e.number.into();
    o["at"] = e.at.into();
    o["session"] = session.into();
    o["text"] = words::line(&e.what).into();
    o
}

fn session_entry_json(what: &Happened) -> serde_json::Value {
    use serde_json::json;
    match what {
        Happened::Joined { who, role: r, invite } => json!({
            "kind": "joined", "who": person(who), "role": role(*r), "invite": invite.as_ref().map(|i| i.to_string())
        }),
        Happened::Left { who } => json!({ "kind": "left", "who": person(who) }),
        Happened::Role { who, was, now, by } => json!({
            "kind": "role", "who": person(who), "was": opt_role(was), "now": opt_role(now), "by": opt_person(by)
        }),
        Happened::InviteMade { invite, by, role: r, seconds } => json!({
            "kind": "invite-made", "invite": invite.to_string(), "by": person(by), "role": role(*r), "seconds": seconds
        }),
        Happened::InviteUsed { invite, by, role: r } => {
            json!({ "kind": "invite-used", "invite": invite.to_string(), "by": person(by), "role": role(*r) })
        }
        Happened::InviteEnded { invite, how, by } => {
            let how = match how {
                InviteEnd::Used { .. } => "used",
                InviteEnd::Expired => "expired",
                InviteEnd::Revoked => "revoked",
                InviteEnd::Failed => "failed",
                InviteEnd::SessionEnded => "session-ended",
                InviteEnd::Said(_) | InviteEnd::Disconnected => "ended",
            };
            json!({ "kind": "invite-ended", "invite": invite.to_string(), "how": how, "by": opt_person(by) })
        }
        Happened::Dropped { entries } => json!({ "kind": "dropped", "entries": entries }),
        Happened::TypingDropped { entries } => json!({ "kind": "typing-dropped", "entries": entries }),
        Happened::SessionEnded => json!({ "kind": "session-ended" }),
        _ => unreachable!("handled by terminal_entry_json"),
    }
}

fn terminal_entry_json(what: &Happened) -> serde_json::Value {
    use serde_json::json;
    match what {
        Happened::Control { terminal, address, moved } => control_entry_json(terminal, address, moved),
        Happened::TerminalStarted { terminal, address, by, command, conversation, folder } => json!({
            "kind": "terminal-started", "terminal": terminal.to_string(), "address": address, "by": opt_person(by),
            "command": command,
            "conversation": conversation.as_ref().map(|c| json!({ "program": c.program, "id": c.id })),
            "folder": folder.as_ref().map(|f| f.to_string_lossy())
        }),
        Happened::TerminalEnded { terminal, address, code, by } => json!({
            "kind": "terminal-ended", "terminal": terminal.to_string(), "address": address, "code": code,
            "by": opt_person(by)
        }),
        Happened::TerminalLost { terminal, address } => {
            json!({ "kind": "terminal-lost", "terminal": terminal.to_string(), "address": address })
        }
        Happened::TerminalRemoved { terminal, address, by } => json!({
            "kind": "terminal-removed", "terminal": terminal.to_string(), "address": address, "by": opt_person(by)
        }),
        Happened::HelperStarted { terminal, address, parent, parent_address, by } => json!({
            "kind": "helper-started", "terminal": terminal.to_string(), "address": address,
            "parent": parent.to_string(), "parent_address": parent_address, "by": person(by)
        }),
        Happened::TypedInto { terminal, address, by, from, from_address, times, last } => json!({
            "kind": "typed-into", "terminal": terminal.to_string(), "address": address, "by": person(by),
            "from": from.as_ref().map(|f| f.to_string()), "from_address": from_address, "times": times,
            "last": last
        }),
        Happened::TakenPrivate { terminal, address, to, by } => json!({
            "kind": "taken-private", "terminal": terminal.to_string(), "address": address, "to": to,
            "by": person(by)
        }),
        Happened::MicUsed { terminal, address, by, times, last } => json!({
            "kind": "mic-used", "terminal": terminal.to_string(), "address": address, "by": person(by),
            "times": times, "last": last
        }),
        Happened::TerminalKept { terminal, address, keep, by } => json!({
            "kind": "terminal-kept", "terminal": terminal.to_string(), "address": address, "keep": keep,
            "by": person(by)
        }),
        _ => unreachable!("handled by session_entry_json"),
    }
}

fn control_entry_json(
    terminal: &yori_client::TerminalId,
    address: &str,
    moved: &yori_client::ControlMove,
) -> serde_json::Value {
    let (how, by, by_an_owner) = match &moved.how {
        ControlHow::Took => ("took", None, false),
        ControlHow::Handed { by } => ("handed", Some(by.clone()), false),
        ControlHow::HandedBack => ("handed-back", None, false),
        ControlHow::FirstKey => ("first-key", None, false),
        ControlHow::Attached => ("attached", None, false),
        ControlHow::Released => ("released", None, false),
        ControlHow::DriverLeft => ("driver-left", None, false),
        ControlHow::Lowered { by, by_an_owner } => ("lowered", by.clone(), *by_an_owner),
        ControlHow::Ended => ("ended", None, false),
        ControlHow::TakenPrivate { by } => ("taken-private", Some(by.clone()), false),
    };
    serde_json::json!({
        "kind": "control", "terminal": terminal.to_string(), "address": address, "how": how,
        "from": opt_person(&moved.from), "to": opt_person(&moved.to), "by": opt_person(&by),
        "by_an_owner": by_an_owner
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_client::{ControlMove, Fingerprint, TerminalId};

    #[test]
    fn an_entry_exports_its_values_and_its_line() {
        let kai = Person {
            name: "kai".into(),
            fingerprint: Fingerprint::parse("4f2c91d077aba91e"),
            is_you: false,
            is_this_device: false,
        };
        let laptop = Person { name: "laptop".into(), fingerprint: None, is_you: true, is_this_device: false };
        let e = HistoryEntry {
            number: 12,
            at: 1_794_373_327_000,
            what: Happened::Control {
                terminal: TerminalId::new("#0000000000000007"),
                address: "api/1".into(),
                moved: ControlMove { from: Some(laptop), to: Some(kai), how: ControlHow::Took },
            },
        };
        let o = entry_json(&e, "api");
        assert_eq!(o["kind"], "control");
        assert_eq!(o["how"], "took");
        assert_eq!(o["to"]["fingerprint"], "4f2c91d077aba91e");
        assert_eq!(o["from"]["you"], true);
        assert_eq!((o["number"].as_u64(), o["at"].as_u64()), (Some(12), Some(1_794_373_327_000)));
        assert_eq!(o["text"], "kai took control of api/1 from laptop");
        assert_eq!(o["session"], "api");
    }

    #[test]
    fn an_end_exports_who_ended_it_and_none_when_it_ended_by_itself() {
        let ended = |by| HistoryEntry {
            number: 4,
            at: 1,
            what: Happened::TerminalEnded {
                terminal: TerminalId::new("#0000000000000007"),
                address: "api/2".into(),
                code: Some(129),
                by,
            },
        };
        let kai = Person { name: "kai".into(), fingerprint: None, is_you: false, is_this_device: false };
        let o = entry_json(&ended(Some(kai)), "api");
        assert_eq!(o["by"], serde_json::json!({ "name": "kai", "fingerprint": null, "you": false }));
        assert_eq!(o["text"], "kai ended api/2 (exit 129)");
        assert!(entry_json(&ended(None), "api")["by"].is_null());
    }

    #[test]
    fn a_start_exports_its_conversation_and_folder_when_it_had_one() {
        let started = |conversation, folder| HistoryEntry {
            number: 3,
            at: 1,
            what: Happened::TerminalStarted {
                terminal: TerminalId::new("#0000000000000007"),
                address: "api/2".into(),
                by: None,
                command: "an-agent".into(),
                conversation,
                folder,
            },
        };
        let conversation = yori_client::Conversation { program: "an-agent".into(), id: "c-1".into() };
        let o = entry_json(&started(Some(conversation), Some("/src/api/web".into())), "api");
        assert_eq!(o["conversation"], serde_json::json!({ "program": "an-agent", "id": "c-1" }));
        assert_eq!(o["folder"], "/src/api/web");
        let o = entry_json(&started(None, None), "api");
        assert_eq!((o["conversation"].is_null(), o["folder"].is_null()), (true, true));
    }
}
