//! What an agent asks of a terminal, asked by a protocol person directly:
//! reading a screen as text, and typing as an agent does, each answered as the
//! daemon decides for their connection.

use super::{Person, Terminal};
use crate::client::{self, Reply};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, Refusal, ScreenText, ServerMsg};

impl Person {
    /// They read `t`'s screen as text, with `history` lines before it,
    /// without attaching it: what the daemon answered.
    /// Fails if it was refused.
    pub async fn reads(&self, t: &Terminal, history: u32) -> Result<ScreenText> {
        self.step(format!("reads {t}'s screen as text"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            let read = |id| ClientMsg::Read { id, terminal: t.address.clone(), history };
            match c.request(read, CHECK_TIMEOUT).await? {
                Some(Reply::Answer(answer)) => match *answer {
                    ServerMsg::Text { text, .. } => Ok(text),
                    other => bail!("{self}'s read of {t} was answered {other:?}"),
                },
                Some(other) => bail!("{self}'s read of {t} was answered {other:?}"),
                None => bail!("{self}'s read of {t} wasn't answered within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// They type `text` into `t` as an agent does (`Send`),
    /// without attaching it: `None` if it was delivered, else how the
    /// daemon refused it.
    pub async fn sends_as_an_agent(&self, t: &Terminal, text: &str) -> Result<Option<Refusal>> {
        self.step(format!("sends {text:?} to {t} as an agent does"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            let send = |id| ClientMsg::Send { id, terminal: t.address.clone(), text: text.into(), enter: true };
            // Up to the daemon's quiet moment, and some.
            let within = yori_proto::timers::get().quiet_most + CHECK_TIMEOUT;
            match c.request(send, within).await? {
                Some(Reply::Done) => Ok(None),
                Some(Reply::Answer(answer)) => match *answer {
                    ServerMsg::Refused { refusal, .. } => Ok(Some(refusal)),
                    other => bail!("{self}'s send to {t} was answered {other:?}"),
                },
                Some(other) => bail!("{self}'s send to {t} was answered {other:?}"),
                None => bail!("{self}'s send to {t} wasn't answered within {}", client::secs(within)),
            }
        })
        .await
    }
}
