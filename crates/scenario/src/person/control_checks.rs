//! Who drives and who is here, as a person sees it: driving, watching, being
//! asked, the driver and the members, and how others are listed.

use crate::client::{self};
use crate::person::{Person, Terminal};
use crate::wait::Expect;
use anyhow::bail;

impl Person {
    /// They drive `t`.
    pub fn drives(&self, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_drives(cli, t);
        }
        if let Some(added) = &self.0.added {
            return added.drives(self, t);
        }
        self.expect(format!("drives {t}"), t.clone(), |v, tv| tv.is_some_and(|tv| tv.drives(v.me)))
    }

    /// They are attached to `t` and someone else (or nobody) drives.
    pub fn is_watching(&self, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_is_watching(cli, t);
        }
        if let Some(added) = &self.0.added {
            return added.is_watching(self, t);
        }
        let name = t.address.clone();
        self.expect(format!("is watching {t}"), t.clone(), move |v, tv| {
            v.is_attached(&name) && tv.is_some_and(|tv| tv.presence.is_some() && !tv.drives(v.me))
        })
    }

    /// As driver of `t`, they were asked for control by `by`.
    pub fn is_asked_by(&self, by: &Person, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_is_asked_by(cli, by, t);
        }
        let what = format!("is asked by {by} to hand over {t}");
        let by = by.clone();
        self.expect(what, t.clone(), move |_, tv| {
            tv.is_some_and(|tv| by.member_id(tv).is_some_and(|id| tv.asked_by.contains(&id)))
        })
    }

    /// They see `driver` driving `t`.
    pub fn sees_driver(&self, t: &Terminal, driver: &Person) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_sees_driver(cli, t, driver);
        }
        if let Some(added) = &self.0.added {
            return added.sees_driver(self, t, driver);
        }
        let what = format!("sees {driver} driving {t}");
        let driver = driver.clone();
        self.expect(what, t.clone(), move |_, tv| {
            tv.is_some_and(|tv| driver.member_id(tv).is_some_and(|id| tv.drives(id)))
        })
    }

    /// They see that nobody drives `t`.
    pub fn sees_nobody_driving(&self, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_sees_nobody_driving(cli, t);
        }
        self.expect(format!("sees nobody driving {t}"), t.clone(), |_, tv| {
            tv.is_some_and(|tv| tv.presence.is_some() && tv.driver().is_none())
        })
    }

    /// They see exactly these people in `t`: watching it (its driver among
    /// them), whoever else is in its session.
    pub fn sees_members(&self, t: &Terminal, members: &[&Person]) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_sees_members(cli, t, members);
        }
        let mut want: Vec<String> = members.iter().map(|p| p.0.name.clone()).collect();
        want.sort();
        self.expect(format!("sees {} in {t}", want.join(", ")), t.clone(), move |_, tv| {
            tv.and_then(|tv| tv.presence.as_ref()).is_some_and(|p| {
                let mut got: Vec<&str> = p.watchers().map(|m| m.name.as_str()).collect();
                got.sort();
                got == want
            })
        })
    }

    /// The member list of `who`'s session, as they get it from its machine,
    /// says `who` watches exactly `watching` and drives exactly `driving`. A
    /// protocol person only.
    pub fn sees_listed_as(&self, who: &Person, watching: &[&Terminal], driving: &[&Terminal]) -> Expect<'_> {
        let names = |ts: &[&Terminal]| -> String {
            if ts.is_empty() {
                "nothing".into()
            } else {
                ts.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", ")
            }
        };
        let what = format!("sees {who} listed watching {} and driving {}", names(watching), names(driving));
        let addresses = |ts: &[&Terminal]| -> Vec<String> {
            let mut all: Vec<String> = ts.iter().map(|t| t.address.clone()).collect();
            all.sort();
            all
        };
        let session = watching.iter().chain(driving).next().map(|t| t.session.clone());
        let (watching, driving) = (addresses(watching), addresses(driving));
        let who = who.clone();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let Some(session) = session.as_deref() else {
                bail!("sees_listed_as needs at least one terminal, to know which session to read")
            };
            let c = self.protocol()?;
            self.0.machine.grant(&c, session)?;
            let says = |list: &[yori_proto::SessionInfo]| -> Option<(Vec<String>, Vec<String>)> {
                let s = list.iter().find(|s| s.name == session)?;
                let id = match &who.0.client {
                    Some(theirs) => theirs.get().id,
                    None => s.members.iter().find(|m| m.name == who.0.name)?.id,
                };
                let m = s.member(id)?;
                let at = |ids: &[u64]| -> Vec<String> {
                    let mut all: Vec<String> = s
                        .terminals
                        .iter()
                        .filter(|t| ids.contains(&t.id))
                        .map(|t| format!("{}/{}", s.name, t.number))
                        .collect();
                    all.sort();
                    all
                };
                Some((at(&m.watching), at(&m.driving)))
            };
            let (last, agreed) =
                c.list_until(within, |list| says(list).is_some_and(|(w, d)| w == watching && d == driving)).await?;
            if agreed {
                return Ok(());
            }
            let seen = match says(&last) {
                Some((w, d)) => format!("watching {w:?} and driving {d:?}"),
                None => format!("{who} not among {session}'s members"),
            };
            bail!("expected: {self} {what}\nstill not so after {}; the last list said {seen}", client::secs(within))
        })
    }
}
