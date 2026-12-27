//! Agent tools in major one. Placement is a hint, including in newer messages.

use super::areas::{Area, Taken};
use crate::agent_tools::{OpenAsked, OpenChanges, OpenFile, OpenInApp, OpenPlacement};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Context as _, Result};
use wire::{from_daemon::Message as FromDaemon, to_daemon::Message as ToDaemon};
use wire::{open_asked::Target as Told, open_in_app::Target as Ask};

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["OpenInApp", "WatchAppActions"],
        to_clients: &["OpenedInApp", "OpenAsked"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::WatchAppActions(_) => Taken::Mine(Ok(ClientMsg::WatchAppActions { id })),
        ToDaemon::OpenInApp(a) => Taken::Mine(target(a.target).map(|ask| ClientMsg::OpenInApp { id, ask })),
        other => Taken::Not(other),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    match msg {
        ClientMsg::WatchAppActions { .. } => Some(ToDaemon::WatchAppActions(wire::WatchAppActions {})),
        ClientMsg::OpenInApp { ask, .. } => {
            Some(ToDaemon::OpenInApp(wire::OpenInApp { target: Some(wire_target(ask)) }))
        }
        _ => None,
    }
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::OpenedInApp(a) => Taken::Mine(Ok(ServerMsg::OpenedInApp { id, delivered_to: a.delivered_to })),
        FromDaemon::OpenAsked(_) if id != 0 => Taken::Mine(Err(anyhow::anyhow!("OpenAsked requires id zero"))),
        FromDaemon::OpenAsked(a) => {
            let raw = a.target.map(|t| match t {
                Told::File(f) => Ask::File(f),
                Told::Changes(c) => Ask::Changes(c),
            });
            Taken::Mine(
                target(raw).map(|target| ServerMsg::OpenAsked(OpenAsked { terminal_id: a.terminal_id, target })),
            )
        }
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    match msg {
        ServerMsg::OpenedInApp { delivered_to, .. } => {
            Some(FromDaemon::OpenedInApp(wire::OpenedInApp { delivered_to: *delivered_to }))
        }
        ServerMsg::OpenAsked(a) => {
            let target = match wire_target(&a.target) {
                Ask::File(f) => Told::File(f),
                Ask::Changes(c) => Told::Changes(c),
            };
            Some(FromDaemon::OpenAsked(wire::OpenAsked { terminal_id: a.terminal_id, target: Some(target) }))
        }
        _ => None,
    }
}

fn target(raw: Option<Ask>) -> Result<OpenInApp> {
    Ok(match raw.context("missing open target")? {
        Ask::File(f) => OpenInApp::File(OpenFile {
            path: f.path,
            line: f.line,
            end_line: f.end_line,
            column: f.column,
            placement: placement(f.placement),
            focus: f.focus,
        }),
        Ask::Changes(c) => OpenInApp::Changes(OpenChanges {
            folder: c.folder,
            file: c.file,
            placement: placement(c.placement),
            focus: c.focus,
        }),
    })
}

fn placement(value: i32) -> OpenPlacement {
    match wire::OpenPlacement::try_from(value) {
        Ok(wire::OpenPlacement::Split) => OpenPlacement::Split,
        Ok(wire::OpenPlacement::Tab) => OpenPlacement::Tab,
        Ok(wire::OpenPlacement::Unspecified) | Err(_) => OpenPlacement::Unspecified,
    }
}

fn wire_target(target: &OpenInApp) -> Ask {
    match target {
        OpenInApp::File(f) => Ask::File(wire::OpenFile {
            path: f.path.clone(),
            line: f.line,
            end_line: f.end_line,
            column: f.column,
            placement: wire_placement(f.placement),
            focus: f.focus,
        }),
        OpenInApp::Changes(c) => Ask::Changes(wire::OpenChanges {
            folder: c.folder.clone(),
            file: c.file.clone(),
            placement: wire_placement(c.placement),
            focus: c.focus,
        }),
    }
}

fn wire_placement(value: OpenPlacement) -> i32 {
    match value {
        OpenPlacement::Unspecified => wire::OpenPlacement::Unspecified.into(),
        OpenPlacement::Split => wire::OpenPlacement::Split.into(),
        OpenPlacement::Tab => wire::OpenPlacement::Tab.into(),
    }
}

#[test]
fn future_placement_hints_leave_the_target_intact() {
    let raw = wire::OpenFile { path: "/file".into(), placement: 1234, ..Default::default() };
    let expected = OpenFile { path: "/file".into(), placement: OpenPlacement::Unspecified, ..Default::default() };
    assert_eq!(target(Some(Ask::File(raw))).unwrap(), OpenInApp::File(expected));
    assert!(target(None).is_err());
}
