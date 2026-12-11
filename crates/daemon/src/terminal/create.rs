//! Making a terminal: one whose program runs in a holder, one that exited
//! as the sessions file kept it, and a kept one whose program is lost.

use super::event::Ending;
use super::{FirstScreen, InHolder, Place, Seat, State, Terminal};
use crate::grant::RecordedStarter;
use crate::link::Link;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use yori_vt::{Screen, clipboard};

impl Terminal {
    /// The terminal whose program runs `in_holder`, at `place`, showing
    /// `first`, started by `started_by`. The caller then puts it in its
    /// session and routes the holder's output to it ([`Link::watch`]).
    pub fn new(
        place: Place,
        started_by: RecordedStarter,
        command: String,
        in_holder: InHolder,
        first: FirstScreen,
    ) -> Arc<Self> {
        let InHolder { link, id: holder_id } = in_holder;
        let FirstScreen { screen, applied, approximate } = first;
        let (events, _) = broadcast::channel(1024);
        // The daemon's screens take programs' status reports and answer
        // their query. A screen the library lost can't, and
        // then the terminal is a plain one.
        let mut screen = screen;
        let _ = screen.set_status_reports(true);
        // A restored screen may have stopped in the middle of a read.
        let clipboard = clipboard::Reads::after(&screen.continuation().unwrap_or_default());
        let (title, folder) = (screen.title(), screen.cwd());
        Arc::new_cyclic(|me| Terminal {
            me: me.clone(),
            id: place.id,
            seat: Mutex::new(Seat { session: place.session, name: place.session_name }),
            number: place.number,
            name: place.name,
            started_by: Mutex::new(started_by),
            starter: Mutex::new(None),
            command,
            link: Mutex::new(link),
            holder_id,
            events,
            state: Mutex::new(State {
                screen,
                applied,
                approximate,
                unreachable: false,
                watchers: BTreeMap::new(),
                driver: None,
                roster: BTreeMap::new(),
                resizes: 0,
                size_owed: false,
                redraw: None,
                redraws_built: 0,
                histories: Vec::new(),
                histories_built: Arc::default(),
                clipboard,
                ended: None,
                log: None,
                history: None,
                title,
                folder,
                folder_read: None,
                started_in: None,
                titled_at: None,
                title_due: false,
                title_timer: None,
                ended_at: None,
                cap_hit: false,
                program: None,
                keep: false,
                agent: Default::default(),
                listed_agent: None,
                program_pid: None,
                token_hash: None,
                answers_from: 0,
                exiting: false,
                exit_order: None,
                asks: Vec::new(),
                not_now: Vec::new(),
                ask_timer: None,
                looking: Default::default(),
                drove_before: None,
                nowhere: Default::default(),
                seen: BTreeMap::new(),
                parent: None,
                outlive: false,
                conversation: None,
                typed_at: None,
                ports: Vec::new(),
                ports_watch: None,
            }),
            saver: Mutex::new(None),
        })
    }

    /// An exited terminal, as the sessions file kept it (no program, no
    /// holder): its last screen, which attaching shows, and how it ended.
    pub fn exited_at(
        place: Place,
        started_by: RecordedStarter,
        command: String,
        screen: Screen,
        approximate: Option<String>,
        code: Option<u32>,
        order: u64,
    ) -> Arc<Self> {
        let t = Terminal::new(
            place,
            started_by,
            command,
            InHolder { link: Link::ended(), id: 0 },
            FirstScreen { screen, applied: 0, approximate },
        );
        {
            let mut state = t.state.lock().unwrap();
            state.ended = Some(Ending::Exited(code));
            state.exit_order = Some(order);
        }
        t
    }

    /// A kept terminal at `place` whose program is gone (no holder has it),
    /// listed `lost (kept)` with `screen`, as one lost while
    /// the daemon runs: it comes back as a fresh shell when the daemon
    /// next starts.
    pub fn lost_kept_at(
        place: Place,
        started_by: RecordedStarter,
        command: String,
        screen: Screen,
        approximate: Option<String>,
    ) -> Arc<Self> {
        let t = Terminal::new(
            place,
            started_by,
            command,
            InHolder { link: Link::ended(), id: 0 },
            FirstScreen { screen, applied: 0, approximate },
        );
        {
            let mut state = t.state.lock().unwrap();
            state.keep = true;
            state.ended = Some(Ending::Lost);
        }
        t
    }
}
