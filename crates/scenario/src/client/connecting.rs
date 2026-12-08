//! A client connecting: the hello and greeting, its view, and the reader task
//! that applies every message and grants credit back.

use super::view::View;
use super::{Client, secs};
use crate::machine::runtime::Grants;
use crate::transcript::Steps;
use anyhow::{Context as _, Result, bail};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Role, ServerMsg};

impl Client {
    /// Say hello over `r`/`w` as `name`, a new client, and start reading.
    /// The transport granted it `role`: Owner of the machine, or (with
    /// `grants`) that role in each session added to them.
    pub async fn connect<R, W>(
        stream: (R, W),
        name: &str,
        granted: (Role, Option<Grants>),
        steps: Arc<Steps>,
        within: Duration,
    ) -> Result<Client>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Client::connect_as(stream, name, granted, steps, within, proto::new_instance()).await
    }

    /// As [`Client::connect`], as the client `instance` (one that connected
    /// before, connecting again).
    pub async fn connect_as<R, W>(
        (r, w): (R, W),
        name: &str,
        (role, grants): (Role, Option<Grants>),
        steps: Arc<Steps>,
        within: Duration,
        instance: u128,
    ) -> Result<Client>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let mut rd = proto::reader(r);
        let mut wr = proto::writer(w);
        proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await?;
        let welcome = tokio::time::timeout(within, proto::recv_greeting(&mut rd))
            .await
            .with_context(|| format!("no welcome from the daemon after {}", secs(within)))??;
        let (id, capabilities) = match welcome {
            // (Its role there is what the grant gives at most: Viewer for a
            // grant of no sessions yet. The harness knows what it granted.)
            Some(Greeting::Welcome(w)) => (w.client_id, w.capabilities),
            Some(Greeting::Refused(e)) => bail!("the daemon turned {name} away: {e}"),
            None => bail!("the daemon hung up on {name}"),
        };
        // Which client it is, before anything it asks.
        proto::send_on(&mut wr, 0, &ClientMsg::Instance { id: instance }).await?;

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
        let (out, mut outbox) = mpsc::unbounded_channel::<(u16, ClientMsg)>();

        let reading = {
            let (view, out) = (view.clone(), out.clone());
            tokio::spawn(async move {
                loop {
                    let msg = proto::recv_on::<_, ServerMsg>(&mut rd).await;
                    let mut v = view.lock().unwrap();
                    let back = match msg {
                        Ok(Some((channel, msg))) => {
                            v.apply(channel, msg, steps.now()).into_iter().map(|m| (channel, m)).collect()
                        }
                        Ok(None) => {
                            v.closed = Some("the daemon closed the connection".into());
                            Vec::new()
                        }
                        Err(e) => {
                            v.closed = Some(format!("{e:#}"));
                            Vec::new()
                        }
                    };
                    let done = v.closed.is_some();
                    drop(v);
                    for m in back {
                        let _ = out.send(m);
                    }
                    bump.send_modify(|n| *n += 1);
                    if done {
                        return;
                    }
                }
            })
        };
        let writing = tokio::spawn(async move {
            while let Some((channel, msg)) = outbox.recv().await {
                if proto::send_on(&mut wr, channel, &msg).await.is_err() {
                    return;
                }
            }
        });
        Ok(Client {
            id,
            role,
            grants,
            capabilities,
            instance,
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
