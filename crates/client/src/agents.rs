//! The **agent state** a person is shown of an agent (product.md, Agent
//! state): worked out here, from what its machine lists
//! (its program's status record, its turns and this person's seen turn),
//! so the app's agents section, pane bar and Agents view, and the command
//! line, can never disagree (D27). Their words (`Needs you`) and values
//! (`needs_you`) are here too, the same for every client; how each is drawn
//! is theirs.
//!
//! A program's own report decides it whenever it has one: *Needs you*
//! while it is blocked or failed, seen or not; *Finished* while it is done
//! or idle and a turn of it has ended that this person hasn't seen (the
//! same turns the "finished" sound counts); *Working* while it
//! works; *Idle* otherwise. A terminal that isn't running (exited, lost or
//! unreachable) is *Exited*, whoever's agent it was.
//!
//! [`rows`] lists every agent a client hears of, most urgent first: what `yori
//! agents` prints. An agent there is a terminal whose program reports its
//! status (it has a record of its own: product.md, Agent); a catalog agent that
//! doesn't report is known only to a client holding the catalog (the app's),
//! which adds those rows itself.

use crate::types::{Agent, Terminal, TerminalState};
use crate::{AgentNeeds, Person, Session};
use std::time::Duration;
use yori_proto::AgentState;

/// What a person is shown of an agent, most urgent first: the order the
/// Agents view's groups and the agents section's go in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    /// It is blocked on a person, or failed (`blocked`, `error`).
    NeedsYou,
    /// A turn of it ended that this person hasn't seen (`done` or `idle`).
    Finished,
    /// It is working.
    Working,
    /// It waits: every turn that ended was seen, or none has ended yet.
    Idle,
    /// Its terminal isn't running: exited, lost or unreachable.
    Exited,
}

impl State {
    /// Every state, most urgent first.
    pub const ALL: [State; 5] = [State::NeedsYou, State::Finished, State::Working, State::Idle, State::Exited];

    /// The state of an agent whose terminal runs, from its report, its
    /// turns and this person's seen turn.
    pub fn of(agent: &Agent) -> State {
        State::of_report(agent.state, agent.turn, agent.seen)
    }

    /// As [`State::of`], from a listing's values: its reported `state`, its
    /// `turn`s and the turn this person has `seen` (every turn, from a
    /// machine that keeps none). For a
    /// client that reads the listing itself (`yori ls`).
    pub fn of_report(state: AgentState, turn: u64, seen: u64) -> State {
        match state {
            AgentState::Blocked | AgentState::Error => State::NeedsYou,
            AgentState::Working => State::Working,
            AgentState::Done | AgentState::Idle if turn > seen => State::Finished,
            AgentState::Done | AgentState::Idle => State::Idle,
        }
    }

    /// In words, as people read it, and as the agents section heads its
    /// groups (plain case): `Needs you`.
    pub fn label(self) -> &'static str {
        match self {
            State::NeedsYou => "Needs you",
            State::Finished => "Finished",
            State::Working => "Working",
            State::Idle => "Idle",
            State::Exited => "Exited",
        }
    }

    /// As a value (`yori agents --json`, `yori ls --json`): `needs_you`.
    pub fn value(self) -> &'static str {
        match self {
            State::NeedsYou => "needs_you",
            State::Finished => "finished",
            State::Working => "working",
            State::Idle => "idle",
            State::Exited => "exited",
        }
    }

    /// The state of terminal `t`'s agent as its listing says it: *Exited*
    /// once it isn't running, else its report's; `None` for a running
    /// terminal that reports nothing (a catalog agent that doesn't report
    /// is the app's to read).
    pub fn of_terminal(t: &Terminal) -> Option<State> {
        match t.state {
            TerminalState::Running => t.agent.as_ref().map(State::of),
            _ => Some(State::Exited),
        }
    }
}

/// Where an agent goes among others, most urgent first:
/// by its state, then, in a state, the one in it longest first.
pub fn urgency(state: State, held: Duration) -> (State, std::cmp::Reverse<Duration>) {
    (state, std::cmp::Reverse(held))
}

/// What an agent needs, in words: `needs permission`, `failed`.
pub fn need(t: &Terminal) -> Option<&'static str> {
    let a = t.agent.as_ref()?;
    match (a.state, a.needs) {
        (AgentState::Blocked, Some(AgentNeeds::Permission)) => Some("needs permission"),
        (AgentState::Blocked, Some(AgentNeeds::Question)) => Some("has a question"),
        (AgentState::Blocked, Some(AgentNeeds::Auth)) => Some("needs a login"),
        (AgentState::Blocked, None) => Some("needs you"),
        (AgentState::Error, _) => Some("failed"),
        _ => None,
    }
}

/// One agent, as a row of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The machine it runs on, as this home calls it (`None`: this one).
    pub machine: Option<String>,
    /// Its session's name.
    pub session: String,
    /// The terminal.
    pub terminal: Terminal,
    /// Its agent state, for this client's person.
    pub state: State,
    /// Its line: what it says it needs while it needs you,
    /// else its title, else the terminal's title, else its program.
    pub line: String,
    /// Who started it.
    pub started_by: Option<Person>,
    /// The address of the terminal it is a helper of, if it is one.
    pub parent: Option<String>,
    /// How long it has been in this state.
    pub held: Duration,
}

impl Row {
    /// Its address: `api/1`.
    pub fn address(&self) -> String {
        format!("{}/{}", self.session, self.terminal.name)
    }
}

/// Every agent in `sessions` (one machine's, `machine` as this home calls
/// it): each terminal whose program reports, in its state for this
/// client's person (their seen turn, as the machine keeps it).
pub fn rows(sessions: &[Session], machine: Option<&str>) -> Vec<Row> {
    let mut rows = Vec::new();
    for s in sessions {
        for t in &s.terminals {
            let Some(a) = t.agent.as_ref() else { continue };
            let Some(state) = State::of_terminal(t) else { continue };
            let line = match state {
                State::NeedsYou => a.msg.clone(),
                _ => None,
            }
            .or_else(|| a.title.clone())
            .or_else(|| t.title.clone())
            .or_else(|| a.app.clone())
            .or_else(|| t.program.as_ref().map(|p| p.name.clone()))
            .unwrap_or_else(|| t.command.clone());
            let parent = t.parent.as_ref().and_then(|p| s.terminals.iter().find(|x| x.id == *p));
            rows.push(Row {
                machine: machine.map(str::to_string),
                session: s.name.clone(),
                terminal: t.clone(),
                state,
                line,
                started_by: t.started_by.clone(),
                parent: parent.map(|p| format!("{}/{}", s.name, p.name)),
                held: a.held(),
            });
        }
    }
    rows
}

/// Most urgent first ([`urgency`]): Needs you, Finished,
/// Working, Idle, then Exited; in each, the one in that state longest
/// first.
pub fn by_urgency(rows: &mut [Row]) {
    rows.sort_by_key(|r| urgency(r.state, r.held));
}

/// Only agents started by this client's person, and so their helpers,
/// which their starter's are (the "Mine only" filter).
pub fn mine(rows: Vec<Row>) -> Vec<Row> {
    let is_mine = |r: &Row| r.started_by.as_ref().is_some_and(|p| p.is_you);
    rows.into_iter().filter(is_mine).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentNeeds;
    use std::time::Instant;

    fn agent(state: AgentState, turn: u64, seen: u64) -> Agent {
        Agent {
            state,
            needs: (state == AgentState::Blocked).then_some(AgentNeeds::Permission),
            app: None,
            title: None,
            msg: None,
            progress: None,
            turn,
            held_when_heard: Duration::ZERO,
            heard: Instant::now(),
            seen,
            asked_at: None,
            moved_since_asked: false,
        }
    }

    #[test]
    fn the_words_come_from_the_state_the_turns_and_what_this_person_has_seen() {
        use AgentState::*;
        // Needs you whether or not seen.
        assert_eq!(State::of(&agent(Blocked, 3, 0)), State::NeedsYou);
        assert_eq!(State::of(&agent(Blocked, 3, 3)), State::NeedsYou);
        assert_eq!(State::of(&agent(Error, 0, 0)), State::NeedsYou);
        // Finished while a turn ended unseen, done or idle alike.
        assert_eq!(State::of(&agent(Done, 2, 1)), State::Finished);
        assert_eq!(State::of(&agent(Idle, 2, 1)), State::Finished);
        // Idle once seen, or before any turn has ended.
        assert_eq!(State::of(&agent(Done, 2, 2)), State::Idle);
        assert_eq!(State::of(&agent(Idle, 0, 0)), State::Idle);
        assert_eq!(State::of(&agent(Done, 0, 0)), State::Idle);
        // Working whatever was seen.
        assert_eq!(State::of(&agent(Working, 4, 1)), State::Working);
        assert_eq!(State::of(&agent(Working, 4, 4)), State::Working);
    }

    #[test]
    fn the_most_urgent_comes_first_and_in_a_state_the_one_in_it_longest() {
        let mut rows = [
            (State::Idle, 5),
            (State::Exited, 1),
            (State::Working, 30),
            (State::NeedsYou, 2),
            (State::Working, 90),
            (State::Finished, 1),
            (State::NeedsYou, 60),
        ];
        rows.sort_by_key(|(s, held)| urgency(*s, Duration::from_secs(*held)));
        assert_eq!(
            rows,
            [
                (State::NeedsYou, 60),
                (State::NeedsYou, 2),
                (State::Finished, 1),
                (State::Working, 90),
                (State::Working, 30),
                (State::Idle, 5),
                (State::Exited, 1),
            ]
        );
        assert!(State::ALL.windows(2).all(|w| w[0] < w[1]));
    }

    fn t(n: u32, state: AgentState, turn: u64, held: u64) -> Terminal {
        Terminal {
            id: crate::TerminalId::new(format!("#{n}")),
            session: crate::SessionId::new("#9"),
            name: n.to_string(),
            folder: None,
            command: "agent".into(),
            title: Some(format!("title {n}")),
            size: crate::Size::new(80, 24),
            state: TerminalState::Running,
            driver: None,
            watchers: vec![],
            keep: false,
            program: None,
            started_by: Some(Person {
                name: "alice".into(),
                fingerprint: None,
                is_you: n % 2 == 1,
                is_this_device: false,
            }),
            agent: Some(Agent {
                msg: Some(format!("msg {n}")),
                held_when_heard: Duration::from_secs(held),
                ..agent(state, turn, 0)
            }),
            parent: None,
            conversation: None,
            ports: Vec::new(),
            mic_ready: false,
        }
    }

    /// `yori agents`' rows, most urgent first, the
    /// longest in its state first; the line is what it needs while it
    /// needs you, else its title; a terminal that reports nothing isn't
    /// one, and an agent's that ended is Exited.
    #[test]
    fn rows_come_most_urgent_first_the_longest_held_first() {
        let mut gone = t(6, AgentState::Working, 0, 1);
        gone.state = TerminalState::Unreachable;
        let session = Session {
            id: crate::SessionId::new("#9"),
            name: "api".into(),
            terminals: vec![
                t(1, AgentState::Idle, 0, 50),
                t(2, AgentState::Working, 0, 10),
                t(3, AgentState::Blocked, 0, 5),
                t(4, AgentState::Done, 1, 7),
                t(5, AgentState::Working, 0, 90),
                gone,
                Terminal { agent: None, ..t(7, AgentState::Idle, 0, 0) },
            ],
            structure: Default::default(),
            role: crate::Role::Owner,
            shared: false,
        };
        let mut rows = rows(std::slice::from_ref(&session), Some("studio"));
        by_urgency(&mut rows);
        let order: Vec<(String, State)> = rows.iter().map(|r| (r.address(), r.state)).collect();
        assert_eq!(
            order,
            [
                ("api/3".to_string(), State::NeedsYou),
                ("api/4".into(), State::Finished),
                ("api/5".into(), State::Working),
                ("api/2".into(), State::Working),
                ("api/1".into(), State::Idle),
                ("api/6".into(), State::Exited),
            ]
        );
        assert_eq!(rows[0].line, "msg 3");
        assert_eq!(rows[1].line, "title 4");
        assert_eq!((rows[0].state.label(), rows[0].state.value()), ("Needs you", "needs_you"));
        let mine: Vec<String> = mine(rows).iter().map(Row::address).collect();
        assert_eq!(mine, ["api/3", "api/5", "api/1"]);
    }
}
