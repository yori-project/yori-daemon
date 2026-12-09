//! Serving a connection in protocol major 1 once it has said hello: it is
//! welcomed with this daemon's capabilities and build, and every request
//! whose message this daemon doesn't know is answered `Unsupported` on
//! its channel and id, and one with a value out of range `Refused` on
//! its id, the connection carrying on. Each area's messages
//! are served here as they join major 1's envelopes.

use crate::Daemon;
use crate::grant::Grant;
use crate::served::Served;
use anyhow::Result;
use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncWrite};
use yori_proto::m1::{self, Request};
use yori_proto::{self as proto, Build};

impl Daemon {
    /// Serve connection `id`, which said hello in major 1, with `grant`,
    /// which the transport gave it, until it hangs up.
    pub(crate) async fn serve_major_one<R, W>(
        &self,
        mut rd: proto::Reader<R>,
        mut wr: proto::Writer<W>,
        id: u64,
        grant: &Grant,
    ) -> Served<R>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let welcome = m1::Welcome {
            client_id: id,
            role: grant.most(),
            capabilities: proto::CAPABILITIES.iter().map(|c| c.to_string()).collect(),
            build: self.build_said(),
        };
        let greeting = Bytes::from(m1::encode_greeting(&m1::Greeting::Welcome(welcome)));
        let ended = match proto::send_frame(&mut wr, greeting).await {
            Ok(()) => answer_requests(&mut rd, &mut wr).await,
            Err(e) => Err(e),
        };
        Served { ended, cut_off: None, reader: Some(rd) }
    }

    /// This daemon's build, as major 1 says it.
    fn build_said(&self) -> Build {
        let build = self.build();
        Build { release: yori_version::Version::parse(&build.version).release.into(), build: build.build.clone() }
    }
}

/// Answer each request read from `rd` on `wr` until the other side hangs
/// up; a frame that isn't an envelope, or a second hello, ends it.
async fn answer_requests<R, W>(rd: &mut proto::Reader<R>, wr: &mut proto::Writer<W>) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    while let Some(frame) = proto::recv_frame(rd).await? {
        match m1::decode_request(&frame)? {
            Request::Unknown(unsupported) => {
                proto::send_frame(wr, Bytes::from(m1::encode_unsupported(&unsupported))).await?;
            }
            Request::Refused(refusal) => proto::send_frame(wr, Bytes::from(m1::encode_refusal(&refusal))).await?,
        }
    }
    Ok(())
}
