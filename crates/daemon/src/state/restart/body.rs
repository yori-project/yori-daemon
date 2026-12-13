//! The restart file's body: Yori's own types as the schema has them, and
//! back, checked where they arrive. The schema keeps each holder's
//! terminals together, by its instance id, so every screen has a key of
//! its own; read back, the screens come holder by holder.

use super::{Carried, Restart, SavedBy, SavedForward, SavedImage, SavedScreen};
use crate::agent::{Record, SavedRecords, Writer};
use crate::file_body::{in_range, required};
use anyhow::{Context as _, Result, bail};
use yori_proto::path_bytes::{bytes_of_path, path_of_bytes};
use yori_proto::{AgentNeeds, AgentState};

/// `restart` as its file's body.
pub(super) fn to_wire(restart: &Restart) -> wire::RestartFile {
    let mut holders: Vec<wire::HolderScreens> = Vec::new();
    for screen in &restart.screens {
        let terminal = screen_to_wire(screen);
        match holders.iter_mut().find(|h| h.instance == screen.instance) {
            Some(holder) => holder.terminals.push(terminal),
            None => holders.push(wire::HolderScreens { instance: screen.instance, terminals: vec![terminal] }),
        }
    }
    let SavedBy { release, build } = restart.saved_by.clone();
    wire::RestartFile {
        required: Vec::new(),
        saved_by: Some(wire::Build { release, build }),
        holders,
        events: restart.events.map(|c| wire::Carried { epoch: c.epoch, seq: c.seq }),
        forwards: forwards_to_wire(&restart.forwards),
    }
}

/// The forwards, kept together by machine as the schema has them.
fn forwards_to_wire(forwards: &[SavedForward]) -> Vec<wire::ForwardedMachine> {
    let mut machines: Vec<wire::ForwardedMachine> = Vec::new();
    for f in forwards {
        let port = wire::ForwardedPort { port: f.port.into(), local: f.local.into() };
        match machines.iter_mut().find(|m| m.key == f.key) {
            Some(machine) => machine.ports.push(port),
            None => machines.push(wire::ForwardedMachine { key: f.key.to_vec(), ports: vec![port] }),
        }
    }
    machines
}

fn forwards_from_wire(machines: Vec<wire::ForwardedMachine>) -> Result<Vec<SavedForward>> {
    let mut forwards = Vec::new();
    for machine in machines {
        let key: [u8; 32] =
            machine.key.try_into().map_err(|_| anyhow::anyhow!("a forwarded machine's key isn't 32 bytes"))?;
        for p in machine.ports {
            forwards.push(SavedForward { key, port: in_range(p.port, "port")?, local: in_range(p.local, "local")? });
        }
    }
    Ok(forwards)
}

/// A restart file's body as Yori's own.
pub(super) fn from_wire(file: wire::RestartFile) -> Result<Restart> {
    let saved_by = required(file.saved_by, "saved_by")?;
    let mut screens = Vec::new();
    for holder in file.holders {
        for terminal in holder.terminals {
            let at = terminal.terminal;
            let screen = screen_from_wire(holder.instance, terminal)
                .with_context(|| format!("the screen of terminal {at} of holder {}", holder.instance))?;
            screens.push(screen);
        }
    }
    Ok(Restart {
        saved_by: SavedBy { release: saved_by.release, build: saved_by.build },
        screens,
        events: file.events.map(|c| Carried { epoch: c.epoch, seq: c.seq }),
        forwards: forwards_from_wire(file.forwards)?,
    })
}

fn screen_to_wire(s: &SavedScreen) -> wire::TerminalScreen {
    wire::TerminalScreen {
        terminal: s.terminal,
        holder: s.holder.clone(),
        name: s.name.clone(),
        cols: s.cols.into(),
        rows: s.rows.into(),
        offset: s.offset,
        image: Some(image_to_wire(&s.screen)),
        approximate: s.approximate.clone(),
        command: s.command.clone(),
        socket: s.socket.as_deref().map(bytes_of_path),
        agent: Some(agent_to_wire(&s.agent)),
    }
}

fn screen_from_wire(instance: u64, s: wire::TerminalScreen) -> Result<SavedScreen> {
    Ok(SavedScreen {
        holder: s.holder,
        instance,
        terminal: s.terminal,
        name: s.name,
        cols: in_range(s.cols, "cols")?,
        rows: in_range(s.rows, "rows")?,
        offset: s.offset,
        screen: image_from_wire(required(s.image, "image")?)?,
        approximate: s.approximate,
        command: s.command,
        socket: s.socket.map(path_of_bytes),
        agent: agent_from_wire(required(s.agent, "agent")?)?,
    })
}

fn image_to_wire(image: &SavedImage) -> wire::Image {
    let image = match image {
        SavedImage::Snapshot { format, ghostty, bytes } => wire::image::Image::Snapshot(wire::Snapshot {
            format: (*format).into(),
            ghostty: ghostty.clone(),
            bytes: bytes.clone(),
        }),
        SavedImage::Redraw(redraw) => wire::image::Image::Redraw(redraw.clone()),
    };
    wire::Image { image: Some(image) }
}

fn image_from_wire(image: wire::Image) -> Result<SavedImage> {
    Ok(match required(image.image, "image")? {
        wire::image::Image::Snapshot(s) => SavedImage::Snapshot {
            format: in_range(s.format, "the snapshot's format")?,
            ghostty: s.ghostty,
            bytes: s.bytes,
        },
        wire::image::Image::Redraw(redraw) => SavedImage::Redraw(redraw),
    })
}

fn agent_to_wire(a: &SavedRecords) -> wire::AgentRecords {
    let records = a.records.iter().map(|(id, r)| record_to_wire(id, r)).collect();
    wire::AgentRecords {
        records,
        turn: a.turn,
        held_from: a.held_from,
        writer: a.writer.map(|w| wire::Writer { pid: w.pid, started: w.started }),
        asked_at: a.asked_at,
        moved: a.moved,
    }
}

fn agent_from_wire(a: wire::AgentRecords) -> Result<SavedRecords> {
    let records = a.records.into_iter().map(|r| {
        let id = r.id.clone();
        record_from_wire(r).map(|record| (id.clone(), record)).with_context(|| format!("status record {id:?}"))
    });
    Ok(SavedRecords {
        records: records.collect::<Result<_>>()?,
        turn: a.turn,
        held_from: a.held_from,
        writer: a.writer.map(|w| Writer { pid: w.pid, started: w.started }),
        asked_at: a.asked_at,
        moved: a.moved,
    })
}

fn record_to_wire(id: &str, r: &Record) -> wire::AgentRecord {
    wire::AgentRecord {
        id: id.to_string(),
        state: state_to_wire(r.state).into(),
        needs: r.needs.map(|needs| needs_to_wire(needs).into()),
        app: r.app.clone(),
        title: r.title.clone(),
        msg: r.msg.clone(),
        progress: r.progress.map(u32::from),
    }
}

fn record_from_wire(r: wire::AgentRecord) -> Result<Record> {
    Ok(Record {
        state: state_from_wire(r.state)?,
        needs: r.needs.map(needs_from_wire).transpose()?,
        app: r.app,
        title: r.title,
        msg: r.msg,
        progress: r.progress.map(|p| in_range(p, "progress")).transpose()?,
    })
}

fn state_to_wire(state: AgentState) -> wire::AgentState {
    match state {
        AgentState::Idle => wire::AgentState::Idle,
        AgentState::Working => wire::AgentState::Working,
        AgentState::Done => wire::AgentState::Done,
        AgentState::Blocked => wire::AgentState::Blocked,
        AgentState::Error => wire::AgentState::Error,
    }
}

/// A record's state. The keeping helpers leave out a record whose state
/// this release doesn't know, so what is left is unset or known.
fn state_from_wire(state: i32) -> Result<AgentState> {
    Ok(match wire::AgentState::try_from(state) {
        Ok(wire::AgentState::Idle) => AgentState::Idle,
        Ok(wire::AgentState::Working) => AgentState::Working,
        Ok(wire::AgentState::Done) => AgentState::Done,
        Ok(wire::AgentState::Blocked) => AgentState::Blocked,
        Ok(wire::AgentState::Error) => AgentState::Error,
        Ok(wire::AgentState::Unspecified) | Err(_) => bail!("state is missing"),
    })
}

fn needs_to_wire(needs: AgentNeeds) -> wire::AgentNeeds {
    match needs {
        AgentNeeds::Permission => wire::AgentNeeds::Permission,
        AgentNeeds::Question => wire::AgentNeeds::Question,
        AgentNeeds::Auth => wire::AgentNeeds::Auth,
    }
}

fn needs_from_wire(needs: i32) -> Result<AgentNeeds> {
    Ok(match wire::AgentNeeds::try_from(needs) {
        Ok(wire::AgentNeeds::Permission) => AgentNeeds::Permission,
        Ok(wire::AgentNeeds::Question) => AgentNeeds::Question,
        Ok(wire::AgentNeeds::Auth) => AgentNeeds::Auth,
        Ok(wire::AgentNeeds::Unspecified) | Err(_) => bail!("needs is set but says nothing"),
    })
}

/// The restart file's generated messages, each nested in the one that uses
/// it, by their own names.
mod wire {
    pub(super) use crate::wire::yori::files::m1::RestartFile;
    pub(super) use crate::wire::yori::files::m1::restart_file::ForwardedMachine;
    pub(super) use crate::wire::yori::files::m1::restart_file::forwarded_machine::ForwardedPort;
    pub(super) use crate::wire::yori::files::m1::restart_file::holder_screens::TerminalScreen;
    pub(super) use crate::wire::yori::files::m1::restart_file::holder_screens::terminal_screen::agent_records::agent_record::{
        AgentNeeds, AgentState,
    };
    pub(super) use crate::wire::yori::files::m1::restart_file::holder_screens::terminal_screen::agent_records::{AgentRecord, Writer};
    pub(super) use crate::wire::yori::files::m1::restart_file::holder_screens::terminal_screen::image::Snapshot;
    pub(super) use crate::wire::yori::files::m1::restart_file::holder_screens::terminal_screen::{AgentRecords, Image, image};
    pub(super) use crate::wire::yori::files::m1::restart_file::{Build, Carried, HolderScreens};
}
