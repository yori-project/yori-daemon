//! What an install or update will do, decided from what looking at the
//! server found, and the lines it is shown and asked about in.

use super::super::Reached;
use super::super::addresses::recorded_ssh;
use super::super::remote;
use super::super::remote::keeping::Keeping;
use super::super::remote::probe::Facts;
use super::super::sending::{From, Sending, size};
use super::Looked;
use yori_net::name::shown_lines as shown;

/// What an install or update will do.
pub(super) struct Plan {
    pub(super) binary: Binary,
    /// Its daemon runs.
    pub(super) running: bool,
    /// How its daemon is kept running.
    pub(super) keeping: Keeping,
}

/// What becomes of `~/.local/bin/yori` there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Binary {
    /// There is no yori there yet: the build is installed.
    Fresh,
    /// Another build is there: the build takes its place.
    Replaced,
    /// The build it would get is there already: it is kept.
    Same,
}

impl Plan {
    /// The plan for a server that is as `facts` says, to get `sending`.
    pub(super) fn new(facts: &Facts, sending: &Sending) -> Plan {
        Plan {
            binary: match facts.yori.as_deref() {
                None => Binary::Fresh,
                Some(sha) if sha == sending.sha => Binary::Same,
                Some(_) => Binary::Replaced,
            },
            running: facts.daemon.is_some(),
            keeping: match (facts.os.as_str(), facts.systemd) {
                ("Darwin", _) => Keeping::Agent,
                (_, true) => Keeping::Unit,
                _ => Keeping::Detached,
            },
        }
    }

    /// The plan's kind, as the events say it.
    pub(super) fn kind(&self) -> &'static str {
        match self.binary {
            Binary::Fresh => "install",
            Binary::Replaced => "update",
            Binary::Same => "same",
        }
    }

    /// What a run that went through did: `installed` or `updated`.
    pub(super) fn word(&self) -> &'static str {
        if self.binary == Binary::Fresh { "installed" } else { "updated" }
    }

    /// What the run comes to, as the events say it: `same`, or
    /// [`Plan::word`].
    pub(super) fn result(&self) -> &'static str {
        if self.binary == Binary::Same { "same" } else { self.word() }
    }

    /// The plan's lines, in the order they are carried out.
    pub(super) fn items(&self, run: &Reached<'_>, looked: &Looked) -> Vec<String> {
        let facts = &looked.facts;
        let server = looked.called.shown(facts.name.as_deref());
        let me_shown = format!("{} ({})", run.me.name, run.me.fingerprint.short());
        let mut lines = vec![self.binary_item(&looked.sending)];
        if let Some(bt) = super::browser_tools::plan_line(facts) {
            lines.push(bt);
        }
        lines.push(self.daemon_item());
        lines.push(format!(
            "run `yori trust add` there: {server} will let this machine, {me_shown}, in as its owner, so it can \
             run anything there as {}",
            shown(&facts.user)
        ));
        if !run.asked.no_agents {
            lines.push(super::agents::plan_line());
        }
        lines.push(format!(
            "record it here as {server}, at {} and the port its daemon says, open it in an editor over ssh as {}, \
             and dial it over QUIC",
            shown(&run.at.host),
            shown(&crate::machines::shown_ssh(&recorded_ssh(run.dest(), run.asked.port)))
        ));
        lines
    }

    /// The line after them, for a fresh install: where its daemon keeps
    /// its home.
    pub(super) fn note(&self, facts: &Facts) -> Option<String> {
        (self.binary == Binary::Fresh).then(|| {
            format!("Its daemon makes its own home, ~/.yori. Nothing outside {}'s home is changed.", shown(&facts.user))
        })
    }

    /// The folders this run makes there, for the binary (and the unit's),
    /// remembered there for removing them later.
    pub(super) fn folders_made<'a>(&self, facts: &'a Facts) -> Vec<&'a str> {
        let unit = self.keeping == Keeping::Unit && !self.running;
        let missing = || facts.missing.iter().map(String::as_str);
        let binary = missing().filter(|d| d.starts_with(".local"));
        let units = missing().filter(|d| unit && d.starts_with(".config"));
        binary.chain(units).collect()
    }

    /// What becomes of `~/.local/bin/yori`.
    fn binary_item(&self, sending: &Sending) -> String {
        let how = match &sending.from {
            From::Copy(_, bytes) => {
                format!("copy yori {} ({}, SHA-256 {}…) over ssh", sending.build, size(*bytes), &sending.sha[..16])
            }
            From::Fetch { with, .. } => format!(
                "fetch yori {} there from its release ({with}), SHA-256 {}… as the release's signed list says",
                sending.build,
                &sending.sha[..16]
            ),
        };
        match self.binary {
            Binary::Same => format!("keep ~/{}: it is this build already ({})", remote::BINARY, sending.build),
            Binary::Fresh => format!("{how} to ~/{}, and check it there before it is used", remote::BINARY),
            Binary::Replaced => format!("{how}, check it, and put it in place of ~/{}", remote::BINARY),
        }
    }

    /// What becomes of its daemon.
    fn daemon_item(&self) -> String {
        match (self.running, self.binary, self.keeping) {
            (true, Binary::Fresh | Binary::Replaced, _) => {
                "run `yori restart` there: its daemon moves onto the new build, keeping every terminal".into()
            }
            (true, Binary::Same, _) => "leave its daemon running as it is".into(),
            (false, _, Keeping::Unit) => format!(
                "start its daemon with a user unit, ~/.config/systemd/user/{}, enabled for every login",
                remote::UNIT
            ),
            (false, _, Keeping::Agent) => {
                format!("start its daemon with a launch agent, ~/Library/LaunchAgents/{}.plist", remote::AGENT)
            }
            (false, _, Keeping::Detached) => "start its daemon detached (there is no user manager there)".into(),
        }
    }
}
