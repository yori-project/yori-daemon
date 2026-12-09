//! A connection settled on `yori-majors`, where the two ends share no
//! protocol major: the listener opens a stream of its own at once and
//! says its majors in one frame, the release left empty since anyone may
//! ask before proving a key, and closes once the dialer has acknowledged
//! it (a lost packet resent meanwhile), or once a handshake's time has
//! passed: it never waits on the dialer to do anything. The dialer says
//! which machine to update.

use super::{Connection, DialError, handshake_time};
use anyhow::Result;
use yori_proto::major::{Majors, Meeting, SPOKEN, Side};
use yori_proto::settle::majors::{MajorsFrame, encode_majors, read_majors};

/// Answer `conn`, settled on `yori-majors`, with the majors this build
/// speaks, and close it once the frame is acknowledged, or within a
/// handshake's time.
pub(super) async fn answer(conn: quinn::Connection) {
    let _ = tokio::time::timeout(handshake_time(), say_majors(&conn)).await;
    conn.close(quinn::VarInt::from_u32(0), b"");
}

/// Say this build's majors on a stream of the listener's own, and wait
/// until the dialer has acknowledged them all, or stopped the stream.
async fn say_majors(conn: &quinn::Connection) -> Result<()> {
    let mut send = conn.open_uni().await?;
    let frame = encode_majors(&MajorsFrame { majors: SPOKEN, release: String::new() })?;
    send.write_all(&frame).await?;
    send.finish()?;
    send.stopped().await?;
    Ok(())
}

/// Why a dial to `name` that settled on `yori-majors` (`conn`) gives no
/// connection, `ours` being the majors the dial offered: the majors its
/// machine speaks, and which machine to update; or, if it said nothing
/// readable, that.
pub(super) async fn told(conn: Connection, name: &str, ours: Option<Majors>) -> DialError {
    let heard = tokio::time::timeout(handshake_time(), hear_majors(&conn)).await;
    conn.close();
    match heard {
        Ok(Ok(frame)) => DialError::NoMajorShared(words(name, frame.majors, ours)),
        Ok(Err(e)) => DialError::NoMajorShared(format!("{name} shares no protocol major with this machine: {e:#}")),
        Err(_) => DialError::NoMajorShared(format!(
            "{name} shares no protocol major with this machine, and said none within {} s",
            handshake_time().as_secs()
        )),
    }
}

async fn hear_majors(conn: &Connection) -> Result<MajorsFrame> {
    let mut recv = conn.inner.accept_uni().await?;
    read_majors(&mut recv).await
}

/// What a dialer that offered `ours` says of `name`, which speaks
/// `theirs`.
fn words(name: &str, theirs: Majors, ours: Option<Majors>) -> String {
    let Some(ours) = ours else {
        return format!("{name} speaks {theirs}, and this dial offered none of the client protocol's majors");
    };
    match ours.meet(theirs) {
        Meeting::Update(Side::This) => format!("{name} speaks {theirs}, and this machine {ours}: update this machine"),
        Meeting::Update(Side::Other) => format!("{name} speaks {theirs}, and this machine {ours}: update {name}"),
        Meeting::Shared(major) => {
            format!("{name} speaks {theirs}, and this machine {ours}, yet it agreed on no name for major {major}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialer_names_the_machine_to_update() {
        let (legacy, one) = (Majors { lowest: 0, highest: 0 }, Majors { lowest: 1, highest: 1 });
        let newer = Majors { lowest: 2, highest: 3 };
        assert_eq!(
            words("studio", newer, Some(legacy)),
            "studio speaks protocol majors 2 to 3, and this machine protocol major 0: update this machine"
        );
        assert_eq!(
            words("studio", legacy, Some(one)),
            "studio speaks protocol major 0, and this machine protocol major 1: update studio"
        );
    }
}
