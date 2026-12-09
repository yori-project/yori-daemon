//! The majors frame: what a listener sends on a connection settled on
//! `yori-majors`, where the two ends share no major, before it closes.

use super::MAGIC;
use crate::major::Majors;
use anyhow::{Context as _, Result, bail};
use tokio::io::{AsyncRead, AsyncReadExt as _};

/// The most bytes of a release the frame carries.
pub const MAX_RELEASE: usize = 64;

/// The most bytes the frame takes after its length.
const MAX_BODY: usize = MAGIC.len() + 2 + 2 + MAX_RELEASE;

/// What a listener speaks, said to a dialer it shares no major with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MajorsFrame {
    pub majors: Majors,
    /// Its release; over the network always empty, since anyone may ask
    /// before proving a key.
    pub release: String,
}

/// `frame` as its bytes: a big-endian `u32` length, [`MAGIC`], the lowest
/// and the highest major one byte each, a big-endian `u16` length and the
/// release. Refused past [`MAX_RELEASE`].
pub fn encode_majors(frame: &MajorsFrame) -> Result<Vec<u8>> {
    let release = frame.release.as_bytes();
    if release.len() > MAX_RELEASE {
        bail!("a release of {} bytes is past the most, {MAX_RELEASE}", release.len());
    }
    let body_length = MAGIC.len() + 2 + 2 + release.len();
    let mut bytes = (body_length as u32).to_be_bytes().to_vec();
    bytes.extend(MAGIC);
    bytes.extend([frame.majors.lowest, frame.majors.highest]);
    bytes.extend((release.len() as u16).to_be_bytes());
    bytes.extend(release);
    Ok(bytes)
}

/// Read a majors frame from `r`: refused when its length or its release's
/// is past the most, it doesn't begin with [`MAGIC`], its lowest major is
/// past its highest, its lengths don't agree, or its release isn't UTF-8.
pub async fn read_majors<R: AsyncRead + Unpin>(r: &mut R) -> Result<MajorsFrame> {
    let length = r.read_u32().await.context("reading the majors frame")? as usize;
    if length > MAX_BODY {
        bail!("a majors frame of {length} bytes is past the most, {MAX_BODY}");
    }
    let mut body = vec![0u8; length];
    r.read_exact(&mut body).await.context("reading the majors frame")?;
    decode_body(&body)
}

fn decode_body(body: &[u8]) -> Result<MajorsFrame> {
    let rest = body.strip_prefix(&MAGIC).context("a majors frame that doesn't begin with YORI")?;
    let [lowest, highest, l0, l1, release @ ..] = rest else { bail!("a majors frame cut short") };
    if lowest > highest {
        bail!("a majors frame whose lowest major, {lowest}, is past its highest, {highest}");
    }
    if usize::from(u16::from_be_bytes([*l0, *l1])) != release.len() {
        bail!("a majors frame whose release's length isn't its own");
    }
    let release = String::from_utf8(release.to_vec()).context("a majors frame whose release isn't UTF-8")?;
    Ok(MajorsFrame { majors: Majors { lowest: *lowest, highest: *highest }, release })
}
