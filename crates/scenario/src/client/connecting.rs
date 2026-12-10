//! A client connecting: the hello and greeting, its view, and the reader task
//! that applies every message and grants credit back.

use super::Client;
use super::speech::{self, Opened, Welcomed};
use super::view::View;
use crate::machine::runtime::Grants;
use crate::transcript::Steps;
use anyhow::Result;
use bytes::Bytes;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use yori_proto::{self as proto, Role};

impl Client {
    /// Say hello on `opened` as `name`, a new client, in the major it
    /// settled on, and start reading. The transport granted it `role`:
    /// Owner of the machine, or (with `grants`) that role in each session
    /// added to them.
    pub async fn connect<R, W>(
        mut opened: Opened<R, W>,
        name: &str,
        (role, grants): (Role, Option<Grants>),
        steps: Arc<Steps>,
        within: Duration,
    ) -> Result<Client>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let Welcomed { id, capabilities } = speech::greet(&mut opened, name, within).await?;
        let Opened { mut rd, mut wr, major } = opened;
        let view = Arc::new(Mutex::new(View {
            me: id,
            channels: BTreeMap::new(),
            terminals: Vec::new(),
            replies: VecDeque::new(),
            replied: 0,
            events: 0,
            unread: BTreeMap::new(),
            closed: None,
            subscription: None,
            transfers: BTreeMap::new(),
            invites: BTreeMap::new(),
            nearby: Vec::new(),
            release: None,
            sees_all: grants.is_none(),
            with_history: BTreeSet::new(),
        }));
        let (bump, changed) = watch::channel(0u64);
        let (out, mut outbox) = mpsc::unbounded_channel::<Bytes>();

        let reading = {
            let (view, out) = (view.clone(), out.clone());
            tokio::spawn(async move {
                loop {
                    let msg = match proto::recv_frame(&mut rd).await {
                        Ok(Some(frame)) => speech::read(major, &frame).map(Some),
                        Ok(None) => Ok(None),
                        Err(e) => Err(e),
                    };
                    let mut v = view.lock().unwrap();
                    let back = match msg {
                        Ok(Some((channel, msg))) => v
                            .apply(channel, msg, steps.now())
                            .iter()
                            .map(|m| speech::frame(major, channel, m))
                            .collect::<Result<Vec<_>>>(),
                        Ok(None) => Err(anyhow::anyhow!("the daemon closed the connection")),
                        Err(e) => Err(e),
                    };
                    let back = back.unwrap_or_else(|e| {
                        v.closed = Some(format!("{e:#}"));
                        Vec::new()
                    });
                    let done = v.closed.is_some();
                    drop(v);
                    for frame in back {
                        let _ = out.send(frame);
                    }
                    bump.send_modify(|n| *n += 1);
                    if done {
                        return;
                    }
                }
            })
        };
        let writing = tokio::spawn(async move {
            while let Some(frame) = outbox.recv().await {
                if proto::send_frame(&mut wr, frame).await.is_err() {
                    return;
                }
            }
        });
        Ok(Client {
            id,
            role,
            grants,
            capabilities,
            major,
            out,
            next_id: AtomicU64::new(1),
            asked_for_control: AtomicU64::new(0),
            sends_from: Mutex::new(None),
            view,
            changed,
            tasks: Mutex::new(vec![reading, writing]),
        })
    }
}
