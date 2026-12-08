//! What a home in the chat owes it, done: its commit
//! posted, the devices it let in added, the history passed to each, a
//! removal the chat relay asked for committed.

#[cfg(feature = "test-hooks")]
use super::cut_pass::CUT_PASS_VAR;
use super::pacing::Kind;
use super::{Runner, Stop};
use crate::Error;
use crate::chat::{DeviceKey, Info, Post, Refusal};
use crate::session_chat::events::ChatEvent;
use crate::session_chat::outcomes::NotAdded;
use crate::session_chat::status::Standing;
use crate::session_chat::work::change::Due;
use crate::session_chat::work::say::InFlight;
use crate::session_chat::work::seal_again;

/// The most things done one after another before the runner looks at
/// the chat again: each add is one, and its history another.
const MOST_DUE: usize = 16;

/// Why a commit this home built wasn't posted.
pub(super) enum Unposted {
    /// The machine refused it for good: it is given up.
    Refused(Refusal),
    /// It wasn't answered: whether it was ordered isn't known. It comes
    /// back if it was; if not, it is posted again from the next status.
    Unanswered(Error),
    /// The machine refused it as passing (`NotKept`, `Restarting`, `Waits`): it stays
    /// kept, and is posted again once the machine says it may be.
    Passing(Refusal),
}

/// What came of adding a waiting device.
pub(super) enum Added {
    /// Its add is posted: it is in the chat once the commit comes back.
    Posted,
    NotAdded(NotAdded),
    Unanswered(Error),
    /// The machine refused its add, or the key package for it, as passing:
    /// what of it is kept stays, asked again once the machine says so.
    Passing(Refusal),
}

impl Runner {
    /// Does what is due in the chat, while this home is in it, until a
    /// commit waits to come back or nothing is due.
    pub(super) async fn work_due(&mut self) -> Result<(), Stop> {
        for _ in 0..MOST_DUE {
            let Some(info) = self.inside() else { return Ok(()) };
            let skip = self.skip.clone();
            let due = self.step(move |step| step.due(&info, &skip)).await?;
            if !self.do_due(due).await? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Does what is due, as far as the machine may be asked now: whether
    /// more may be done after it before the runner looks again.
    async fn do_due(&mut self, due: Due) -> Result<bool, Stop> {
        if due_kind(&due).is_some_and(|kind| !self.may_ask(kind)) {
            return Ok(false);
        }
        match due {
            Due::Nothing => Ok(false),
            Due::Post(post) => self.post_due(post).await.map(|()| false),
            Due::Fetch(device) => self.add_due(device).await,
            Due::Pass { to, pieces } => self.pass(to, pieces).await.map(|()| true),
            Due::SealedAgain(sealed_again) => self.post_sealed_again(sealed_again).await.map(|()| true),
            Due::GaveUp(device) => self.tell(ChatEvent::AddGivenUp { device }).map(|()| true),
        }
    }

    /// Adds a waiting device this home let in: whether more may be done
    /// after it (one not added is skipped until the status changes).
    async fn add_due(&mut self, device: DeviceKey) -> Result<bool, Stop> {
        match self.add_device(device).await? {
            Added::Posted => Ok(false),
            Added::Passing(refusal) => self.refused_as_passing(refusal).await.map(|()| false),
            Added::NotAdded(_) | Added::Unanswered(_) => {
                self.skip.push(device);
                Ok(true)
            }
        }
    }

    /// Posts a commit that was due: one refused as passing stays kept.
    async fn post_due(&mut self, post: Post) -> Result<(), Stop> {
        match self.post_change(post).await? {
            Err(Unposted::Passing(refusal)) => self.refused_as_passing(refusal).await,
            Ok(()) | Err(Unposted::Refused(_) | Unposted::Unanswered(_)) => Ok(()),
        }
    }

    /// The machine refused what was due as passing: a chat that waits on
    /// it is said to; what was refused `NotKept` waits for its word.
    async fn refused_as_passing(&mut self, refusal: Refusal) -> Result<(), Stop> {
        match refusal {
            Refusal::Waits(why) => self.stand(self.waits(why)).await,
            _ => Ok(()),
        }
    }

    /// The chat as the machine told it, while this home is in it.
    pub(super) fn inside(&self) -> Option<Info> {
        if self.standing != Some(Standing::Inside) {
            return None;
        }
        self.told.as_ref().and_then(|told| told.open().cloned())
    }

    /// Posts a commit this home built. One refused for good is given up;
    /// one another commit was ordered before comes back undone with that
    /// commit, and is built again from there.
    pub(super) async fn post_change(&mut self, post: Post) -> Result<Result<(), Unposted>, Stop> {
        let session = self.place.session.clone();
        let answer = self.core.post_chat(&session, post).await;
        self.heard(Kind::Commit, &answer);
        match answer {
            Ok(Ok(_) | Err(Refusal::StaleEpoch(_))) => Ok(Ok(())),
            Ok(Err(refusal @ (Refusal::NotKept | Refusal::Restarting | Refusal::Waits(_)))) => {
                Ok(Err(Unposted::Passing(refusal)))
            }
            Ok(Err(refusal)) => {
                self.step(|step| step.withdraw()).await?;
                Ok(Err(Unposted::Refused(refusal)))
            }
            Err(error) => Ok(Err(Unposted::Unanswered(error))),
        }
    }

    /// Adds `device`, a waiting device: with a key package taken for it
    /// before, or one the machine gives now. Whether this home is busy is
    /// asked before one is taken, and one taken is kept until it is used.
    pub(super) async fn add_device(&mut self, device: DeviceKey) -> Result<Added, Stop> {
        let mut given = None;
        loop {
            let fetched_now = given.is_some();
            let post = match self.step(move |step| step.begin_add(device, given)).await? {
                Ok(Due::Post(post)) => post,
                Ok(Due::Fetch(_)) if !fetched_now => match self.fetch(device).await {
                    Ok(key_package) => {
                        given = Some(key_package);
                        continue;
                    }
                    Err(not) => return Ok(not),
                },
                Ok(_) => return Ok(Added::NotAdded(NotAdded::NotWaiting)),
                Err(not_added) => return Ok(Added::NotAdded(not_added)),
            };
            return Ok(match self.post_change(post).await? {
                Ok(()) => Added::Posted,
                Err(Unposted::Refused(refusal)) => Added::NotAdded(NotAdded::Refused(refusal)),
                Err(Unposted::Unanswered(error)) => Added::Unanswered(error),
                Err(Unposted::Passing(refusal)) => Added::Passing(refusal),
            });
        }
    }

    /// Posts each message sealed again for a client of the home that
    /// ended, whose sender waits for no answer: kept once the machine
    /// ordered it; refused as stale, set aside to be sealed again; refused
    /// otherwise or not answered, set aside as it is (another client of
    /// the home may post the same bytes: [`seal_again::Heard::Unknown`]).
    async fn post_sealed_again(&mut self, sealed_again: Vec<InFlight>) -> Result<(), Stop> {
        for in_flight in sealed_again {
            let post = Post::ToChat(in_flight.ciphertext().to_vec());
            let answer = self.core.post_chat(&self.place.session, post).await;
            self.heard(Kind::Post, &answer);
            let passing = super::caught_up::refused_as_passing(&answer);
            let heard = seal_again::heard(&answer);
            self.step(move |step| step.sealed_again_heard(&in_flight, heard)).await?;
            self.tell_kept();
            if passing {
                break;
            }
        }
        Ok(())
    }

    /// A key package of `device`, from the machine.
    async fn fetch(&mut self, device: DeviceKey) -> Result<Vec<u8>, Added> {
        let answer = self.core.chat_key_package(&self.place.session, device).await;
        self.heard(Kind::Commit, &answer);
        match answer {
            Ok(Ok(key_package)) => Ok(key_package),
            Ok(Err(refusal @ (Refusal::NotKept | Refusal::Restarting | Refusal::Waits(_)))) => {
                Err(Added::Passing(refusal))
            }
            Ok(Err(refusal)) => Err(Added::NotAdded(NotAdded::Refused(refusal))),
            Err(error) => Err(Added::Unanswered(error)),
        }
    }

    /// Passes the pieces of history to the device this home added, the
    /// next first. Those posted are said passed even when a connection
    /// ends: the rest go from the next status. One the machine refused
    /// ends it: the device left, or can't be passed more. Either end is
    /// what `passing` answers from then on.
    async fn pass(&mut self, to: DeviceKey, pieces: Vec<Vec<u8>>) -> Result<(), Stop> {
        #[cfg(feature = "test-hooks")]
        self.cut_for_tests();
        let mut posted = 0;
        for piece in pieces {
            let answer = self.core.post_chat(&self.place.session, Post::History { to, piece }).await;
            self.heard(Kind::Post, &answer);
            match answer {
                Ok(Ok(_)) => posted += 1,
                // Refused as passing: the rest go once the machine says so
                // (a piece of history never pushes anything out: it waits
                // for room).
                Ok(Err(Refusal::NotKept | Refusal::Restarting | Refusal::Waits(_) | Refusal::MachineFull(_))) => break,
                Ok(Err(_)) => {
                    self.step(|step| step.stop_adding()).await?;
                    self.passed_here.push((to, false));
                    return Ok(());
                }
                Err(_) => break,
            }
        }
        if self.step(move |step| step.passed(posted)).await? {
            self.passed_here.push((to, true));
        }
        Ok(())
    }

    /// Tests only ([`CUT_PASS_VAR`]): once, as a pass begins, the
    /// connection to the machine is cut, as a network that drops it
    /// would, and kept cut until this client has said how passing went
    /// (`Passing::Unfinished`): then it is dialed again.
    #[cfg(feature = "test-hooks")]
    fn cut_for_tests(&mut self) {
        if std::mem::take(&mut self.cut_pass) {
            eprintln!(
                "{CUT_PASS_VAR} is set: this client cut its connection as it passed the chat on (for tests only)"
            );
            self.core.hold(true);
            self.cut_held = true;
        }
    }
}

/// The kind of request doing `due` asks of the machine, if it asks one.
fn due_kind(due: &Due) -> Option<Kind> {
    match due {
        Due::Post(_) | Due::Fetch(_) => Some(Kind::Commit),
        Due::Pass { .. } | Due::SealedAgain(_) => Some(Kind::Post),
        Due::Nothing | Due::GaveUp(_) => None,
    }
}
