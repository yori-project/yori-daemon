//! Orchestration, each way: a helper started, text typed and keys pressed
//! into a terminal, its screen read as text, and which terminal a
//! connection was made from.

use super::areas::{Area, Taken};
use super::checked::{required, u8_of, u16_of};
use super::listing::{agent_of, wire_agent};
use crate::utf8_bytes::{bytes_of_texts, maybe_text_of_bytes, texts_of_bytes};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, KeyPress, NamedKey, Placed, ScreenText, ServerMsg};
use anyhow::{Context as _, Result, bail};
use wire::from_daemon::Message as FromDaemon;
use wire::named_key::{Key, Named};
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Run", "Send", "Keys", "Read", "Caller"],
        to_clients: &["Ran", "Text", "Caller"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Run(r) => run_of(id, r),
        ToDaemon::Send(s) => Ok(ClientMsg::Send { id, terminal: s.terminal, text: s.text, enter: s.enter }),
        ToDaemon::Keys(k) => k.keys.into_iter().map(key_press_of).collect::<Result<_>>().map(|keys| ClientMsg::Keys {
            id,
            terminal: k.terminal,
            keys,
        }),
        ToDaemon::Read(r) => Ok(ClientMsg::Read { id, terminal: r.terminal, history: r.history }),
        ToDaemon::Caller(_) => Ok(ClientMsg::Caller { id }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn run_of(id: u64, r: wire::Run) -> Result<ClientMsg> {
    Ok(ClientMsg::Run {
        id,
        name: r.name,
        command: texts_of_bytes("an argument", r.command)?,
        cwd: maybe_text_of_bytes("the working folder", r.cwd)?,
        outlive: r.outlive,
    })
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Run { name, command, cwd, outlive, .. } => ToDaemon::Run(wire::Run {
            name: name.clone(),
            command: bytes_of_texts(command),
            cwd: cwd.clone().map(String::into_bytes),
            outlive: *outlive,
        }),
        ClientMsg::Send { terminal, text, enter, .. } => {
            ToDaemon::Send(wire::SendText { terminal: terminal.clone(), text: text.clone(), enter: *enter })
        }
        ClientMsg::Keys { terminal, keys, .. } => {
            ToDaemon::Keys(wire::Keys { terminal: terminal.clone(), keys: keys.iter().map(wire_key_press).collect() })
        }
        ClientMsg::Read { terminal, history, .. } => {
            ToDaemon::Read(wire::ReadScreen { terminal: terminal.clone(), history: *history })
        }
        ClientMsg::Caller { .. } => ToDaemon::Caller(wire::Caller {}),
        _ => return None,
    })
}

fn key_press_of(k: wire::KeyPress) -> Result<KeyPress> {
    let key = named_key_of(required("a key", k.key.and_then(|k| k.key))?)?;
    Ok(KeyPress { key, ctrl: k.ctrl, alt: k.alt, shift: k.shift })
}

/// Each named key, as the wire and as Yori's own name it: one table, read
/// both ways.
const NAMED: [(Named, NamedKey); 15] = [
    (Named::Enter, NamedKey::Enter),
    (Named::Escape, NamedKey::Escape),
    (Named::Tab, NamedKey::Tab),
    (Named::Space, NamedKey::Space),
    (Named::Backspace, NamedKey::Backspace),
    (Named::Delete, NamedKey::Delete),
    (Named::Insert, NamedKey::Insert),
    (Named::Home, NamedKey::Home),
    (Named::End, NamedKey::End),
    (Named::PageUp, NamedKey::PageUp),
    (Named::PageDown, NamedKey::PageDown),
    (Named::Up, NamedKey::Up),
    (Named::Down, NamedKey::Down),
    (Named::Left, NamedKey::Left),
    (Named::Right, NamedKey::Right),
];

/// A key as the wire names it: a key this build doesn't know (a later
/// release's) refuses the request, since nothing could press it.
fn named_key_of(key: Key) -> Result<NamedKey> {
    match key {
        Key::Char(c) => Ok(NamedKey::Char(char::from_u32(c).with_context(|| format!("{c:#x} isn't a character"))?)),
        Key::Function(n) => Ok(NamedKey::F(u8_of("function key", n)?)),
        Key::Named(n) => match NAMED.iter().find(|(named, _)| i32::from(*named) == n) {
            Some((_, key)) => Ok(*key),
            None if n == i32::from(Named::Unspecified) => bail!("a key is missing"),
            None => bail!("key {n} isn't one this release knows"),
        },
    }
}

fn wire_key_press(k: &KeyPress) -> wire::KeyPress {
    let key = Some(wire::NamedKey { key: Some(wire_named_key(k.key)) });
    wire::KeyPress { key, ctrl: k.ctrl, alt: k.alt, shift: k.shift }
}

fn wire_named_key(key: NamedKey) -> Key {
    match key {
        NamedKey::Char(c) => Key::Char(c.into()),
        NamedKey::F(n) => Key::Function(n.into()),
        named => {
            let (wire, _) = NAMED.iter().find(|(_, own)| *own == named).expect("every named key is in the table");
            Key::Named((*wire).into())
        }
    }
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Ran(r) => ran_of(id, r),
        FromDaemon::Text(t) => screen_text_of(t).map(|text| ServerMsg::Text { id, text }),
        FromDaemon::Caller(c) => Ok(ServerMsg::Caller { id, caller: c.terminal.map(placed_of) }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn ran_of(id: u64, r: wire::Ran) -> Result<ServerMsg> {
    let helper = placed_of(required("the helper", r.helper)?);
    Ok(ServerMsg::Ran { id, helper, parent: placed_of(required("the helper's parent", r.parent)?) })
}

fn placed_of(p: wire::Placed) -> Placed {
    Placed { id: p.id, address: p.address }
}

fn wire_placed(p: &Placed) -> wire::Placed {
    wire::Placed { id: p.id, address: p.address.clone() }
}

fn screen_text_of(t: wire::ScreenText) -> Result<ScreenText> {
    Ok(ScreenText {
        lines: t.lines,
        history: t.history,
        cursor: (u16_of("the cursor's column", t.cursor_col)?, u16_of("the cursor's row", t.cursor_row)?),
        cols: u16_of("cols", t.cols)?,
        rows: u16_of("rows", t.rows)?,
        title: t.title,
        folder: maybe_text_of_bytes("the terminal's folder", t.folder)?,
        alternate: t.alternate,
        agent: t.agent.map(agent_of).transpose()?.flatten(),
    })
}

fn wire_screen_text(t: &ScreenText) -> wire::ScreenText {
    wire::ScreenText {
        lines: t.lines.clone(),
        history: t.history.clone(),
        cursor_col: t.cursor.0.into(),
        cursor_row: t.cursor.1.into(),
        cols: t.cols.into(),
        rows: t.rows.into(),
        title: t.title.clone(),
        folder: t.folder.clone().map(String::into_bytes),
        alternate: t.alternate,
        agent: t.agent.as_ref().map(wire_agent),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Ran { helper, parent, .. } => {
            FromDaemon::Ran(wire::Ran { helper: Some(wire_placed(helper)), parent: Some(wire_placed(parent)) })
        }
        ServerMsg::Text { text, .. } => FromDaemon::Text(wire_screen_text(text)),
        ServerMsg::Caller { caller, .. } => {
            FromDaemon::Caller(wire::CalledFrom { terminal: caller.as_ref().map(wire_placed) })
        }
        _ => return None,
    })
}
