//! Expectations after a daemon restart: a screen rebuilt approximately, and
//! the agent statuses the daemon kept.

use crate::person::describe::describe;
use crate::person::{Person, Terminal};
use crate::wait::Expect;
use anyhow::{Result, bail};

// Expectations after a daemon restart (S-023).
impl Person {
    /// The daemon told them the screen of `t` was rebuilt from buffered
    /// output after a crash: approximate.
    pub fn sees_screen_marked_approximate(&self, t: &Terminal) -> Expect<'_> {
        self.expect(format!("is told the screen of {t} was rebuilt (approximate)"), t.clone(), |_, tv| {
            tv.is_some_and(|tv| tv.approximate)
        })
    }

    /// The daemon last told them `t`'s agent status: its
    /// state (`None`: no record), what it needs, its turns, and whether it
    /// came as a change (`live`) or as how it was when the channel opened.
    pub fn sees_agent_status(
        &self,
        t: &Terminal,
        state: Option<yori_proto::AgentState>,
        needs: Option<yori_proto::AgentNeeds>,
        turn: u64,
        live: bool,
    ) -> Expect<'_> {
        let what = format!(
            "is told {t}'s agent is {} (needs {needs:?}), turn {turn}, {}",
            state.map_or("without a record".to_string(), |s| format!("{s:?}")),
            if live { "as it changed" } else { "as it was" }
        );
        self.expect(what, t.clone(), move |_, tv| {
            tv.and_then(|tv| tv.agent.last())
                .is_some_and(|s| s.state == state && s.needs == needs && s.turn == turn && s.live == live)
        })
    }

    /// They were told `t`'s agent status exactly `n` times in all, across
    /// attaches.
    pub fn sees_agent_statuses(&self, t: &Terminal, n: usize) -> Expect<'_> {
        self.expect(format!("was told {t}'s agent status {n} times"), t.clone(), move |_, tv| {
            tv.map_or(0, |tv| tv.agent.len()) == n
        })
    }

    /// The screen of `t` they were drawn was never marked approximate.
    /// Checks at once: put it after a positive check.
    pub fn was_shown_an_exact_screen(&self, t: &Terminal) -> Result<()> {
        let result = self.client_for(t).and_then(|c| {
            c.with(|v| match v.terminal(&t.address) {
                None => bail!("{self} never attached to {t}"),
                Some(tv) if tv.approximate => {
                    bail!("{self} was told the screen of {t} is approximate\n{}", describe(&self.0.name, t, v))
                }
                Some(_) => Ok(()),
            })
        });
        self.0.steps.record_now(&self.0.name, format!("was shown the exact screen of {t}"), result)
    }
}
