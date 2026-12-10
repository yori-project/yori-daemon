//! Approach a holder of legacy (0.1.1's and older, revisions 1 to 9) in
//! its hello, through the frozen `yori_proto::legacy`, as 0.1.1 does: at
//! the lower of its revision and 9.

use super::Speaks;
use super::connect::{Greeted, Introduced, Unspoken, introduced};
use anyhow::Result;
use tokio::io::{AsyncRead, AsyncWrite};
use yori_proto::holder::{self as hp, FromHolder, Hello};
use yori_proto::legacy::holder as legacy;
use yori_proto::{recv, send};

/// Say this daemon's hello to a holder of legacy, with its `version` as
/// legacy says it, and read the holder's hello and first message: its
/// terminals, with the folder each started in from a holder of revision 9.
/// An error: it hung up or said something unreadable.
pub(super) async fn greet_legacy<R, W>(
    r: R,
    w: W,
    mine: &Hello,
    version: &str,
) -> Result<Result<Greeted<R, W>, Unspoken>>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (mut rd, mut wr) = (hp::reader(r), hp::writer(w));
    send(&mut wr, &legacy::Hello::from_daemon(mine, version)).await?;
    let Some(hello) = recv::<_, legacy::Hello>(&mut rd).await? else {
        return Ok(Err(Unspoken::never("it hung up without saying hello".into())));
    };
    if hello.generation != legacy::GENERATION {
        let why = format!(
            "it speaks holder protocol generation {}, and this daemon speaks generation {}",
            hello.generation,
            legacy::GENERATION
        );
        let introduced = Introduced { generation: hello.generation, revision: hello.revision, hello: hello.into() };
        return Ok(Err(Unspoken { introduced: Some(introduced), why, never: true }));
    }
    let speaks = Speaks::Legacy { revision: hello.revision.min(legacy::REVISION) };
    let first = match recv::<_, legacy::FromHolder>(&mut rd).await? {
        Some(legacy::FromHolder::Terminals(held)) => match with_folders(&mut rd, held, speaks).await? {
            Some(held) => Some(FromHolder::Terminals { held, more: false }),
            // A hang-up between its terminals and where they started is a
            // hang-up: it is reached again, never adopted without them.
            None => {
                let why = "it hung up before saying where its terminals started".to_string();
                return Ok(Err(Unspoken { introduced: Some(introduced(hello.into(), speaks)), why, never: false }));
            }
        },
        other => other.and_then(legacy::FromHolder::into_own),
    };
    Ok(Ok(Greeted { hello: hello.into(), speaks, first, rd, wr }))
}

/// A holder's terminals, each with the folder its program started in, as
/// a holder of revision 9 says right after them (none from an older one).
/// `None`: it hung up before saying them.
async fn with_folders<R: AsyncRead + Unpin>(
    rd: &mut hp::Reader<R>,
    held: Vec<legacy::Held>,
    speaks: Speaks,
) -> Result<Option<Vec<hp::Held>>> {
    if !speaks.has(9) {
        return Ok(Some(held.into_iter().map(|h| h.own_with_folder(None)).collect()));
    }
    let mut folders = match recv::<_, legacy::FromHolder>(rd).await? {
        Some(legacy::FromHolder::StartedFolders(folders)) => folders,
        None => return Ok(None),
        Some(other) => anyhow::bail!("it sent {other:?} instead of its terminals' folders"),
    };
    let held = held
        .into_iter()
        .map(|h| {
            let folder = folders.iter_mut().find(|f| f.id == h.id).and_then(|f| f.folder.take());
            h.own_with_folder(folder)
        })
        .collect();
    Ok(Some(held))
}

#[cfg(test)]
mod tests;
