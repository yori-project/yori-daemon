//! mDNS through mdns-sd: a daemon's record announced, and the one
//! looking every watch and browse shares.

use super::{BROWSE_TIME, Known, MAX_NEARBY, Nearby, Record, SERVICE};
use anyhow::{Context as _, Result};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, Weak};

/// mDNS through mdns-sd, started the first time it is needed.
#[derive(Default)]
pub(super) struct Mdns {
    pub(super) state: Arc<Mutex<MdnsState>>,
}

#[derive(Default)]
pub(super) struct MdnsState {
    daemon: Option<mdns_sd::ServiceDaemon>,
    /// The full name of what is registered now, and its record.
    registered: Option<(String, Record)>,
    /// The one looking under way, shared by every watch and browse (the
    /// responder tells one listener a service): what it knows of now.
    pub(super) looking: Option<Arc<tokio::sync::watch::Sender<Known>>>,
}

impl Drop for MdnsState {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.take() {
            if let Some((name, _)) = self.registered.take() {
                let _ = d.unregister(&name);
            }
            let _ = d.shutdown();
        }
    }
}

impl MdnsState {
    /// Stop the responder, unless something is announced or looked for.
    fn stop(&mut self) {
        if self.registered.is_none()
            && self.looking.is_none()
            && let Some(d) = self.daemon.take()
        {
            let _ = d.shutdown();
        }
    }

    /// Forget a responder that has gone by itself (its thread ended), so
    /// the next thing that needs one starts a fresh one rather than being
    /// refused by the dead one for good; what was announced is announced
    /// again on it.
    fn revive(&mut self) {
        let gone = |d: &mdns_sd::ServiceDaemon| match d.status() {
            Ok(status) => matches!(status.try_recv(), Ok(mdns_sd::DaemonStatus::Shutdown)),
            Err(mdns_sd::Error::Again) => false,
            Err(_) => true,
        };
        if self.daemon.as_ref().is_some_and(gone) {
            self.daemon = None;
            if let Some((_, record)) = self.registered.take() {
                self.register(record);
            }
        }
    }

    /// Announce `record` on the responder (started if need be), noting it
    /// as registered if it took it.
    fn register(&mut self, record: Record) {
        // The instance and host are named by the fingerprint, which is
        // unique, so two machines called the same never clash.
        let instance = format!("{}-{}", record.name, record.fingerprint.hex());
        let host = format!("yori-{}.local.", record.fingerprint.hex());
        let props = record.properties();
        let info = mdns_sd::ServiceInfo::new(SERVICE, &instance, &host, "", record.port, props.as_slice());
        let Ok(info) = info else { return };
        let info = info.enable_addr_auto();
        let full = info.get_fullname().to_string();
        if let Ok(d) = self.daemon()
            && d.register(info).is_ok()
        {
            self.registered = Some((full, record));
        }
    }

    fn daemon(&mut self) -> Result<&mdns_sd::ServiceDaemon> {
        if self.daemon.is_none() {
            self.daemon = Some(mdns_sd::ServiceDaemon::new().context("starting mDNS")?);
        }
        Ok(self.daemon.as_ref().expect("just made"))
    }
}

impl Mdns {
    pub(super) fn announce(&self, record: Option<Record>) {
        let mut s = self.state.lock().unwrap();
        s.revive();
        if s.registered.as_ref().map(|(_, r)| r) == record.as_ref() {
            return;
        }
        if let Some((name, _)) = s.registered.take()
            && let Some(d) = &s.daemon
        {
            let _ = d.unregister(&name);
        }
        let Some(record) = record else {
            // Withdrawn, and nothing else needs it: the responder stops.
            s.stop();
            return;
        };
        s.register(record);
    }

    /// What the one looking knows of, kept current: started here unless
    /// one is under way, and stopped once nothing reads it any more.
    pub(super) fn watch(&self) -> Result<tokio::sync::watch::Receiver<Known>> {
        self.watch_with(|s| {
            s.revive();
            let events = s.daemon()?.browse(SERVICE).context("looking for machines on the LAN")?;
            Ok(events.into_stream())
        })
    }

    /// As [`Mdns::watch`], the responder's browse begun by `browse` (a
    /// test's stand-in for it): only when no looking is under way, which
    /// is shared otherwise.
    pub(super) fn watch_with<S>(
        &self,
        browse: impl FnOnce(&mut MdnsState) -> Result<S>,
    ) -> Result<tokio::sync::watch::Receiver<Known>>
    where
        S: futures_util::Stream<Item = mdns_sd::ServiceEvent> + Send + 'static,
    {
        let mut s = self.state.lock().unwrap();
        if let Some(looking) = &s.looking {
            return Ok(looking.subscribe());
        }
        let events = match browse(&mut s) {
            Ok(events) => events,
            Err(e) => {
                // Started for this alone: it stops again.
                s.stop();
                return Err(e);
            }
        };
        let (looking, known) = tokio::sync::watch::channel(Known::new());
        let looking = Arc::new(looking);
        s.looking = Some(looking.clone());
        tokio::spawn(look(Arc::downgrade(&self.state), events, looking));
        Ok(known)
    }

    /// What a looking of [`BROWSE_TIME`] finds.
    pub(super) async fn browse(&self) -> Result<Vec<Nearby>> {
        let known = self.watch()?;
        tokio::time::sleep(BROWSE_TIME).await;
        let found = known.borrow().values().cloned().collect();
        Ok(found)
    }
}

/// The machine a resolved service is, if it is one a daemon could have
/// announced: anything else is ignored.
fn resolved(info: &mdns_sd::ResolvedService) -> Option<Nearby> {
    let get = |k: &str| info.get_property_val_str(k);
    let record = get("n").zip(get("fp")).and_then(|(n, fp)| Record::read(n, fp, info.get_port(), get("t")))?;
    let mut addresses: Vec<SocketAddr> =
        info.get_addresses().iter().map(|ip| SocketAddr::new(ip.to_ip_addr(), record.port)).collect();
    addresses.sort();
    addresses.truncate(crate::address::MAX_ADDRESSES);
    Some(Nearby { record, addresses })
}

/// The one looking: what the responder finds and loses, kept in `known`
/// as it says it, until nothing reads `known` any more (then the browse
/// stops, and the responder with it unless something is announced) or the
/// responder has gone (`events` ends).
async fn look(
    state: Weak<Mutex<MdnsState>>,
    events: impl futures_util::Stream<Item = mdns_sd::ServiceEvent> + Send,
    known: Arc<tokio::sync::watch::Sender<Known>>,
) {
    use futures_util::StreamExt as _;
    let mut events = std::pin::pin!(events);
    // The fingerprint each service announced: a removal names the service.
    let mut services: BTreeMap<String, [u8; 8]> = BTreeMap::new();
    loop {
        tokio::select! {
            event = events.next() => match event {
                Some(event) => heard(event, &known, &mut services),
                // The responder has gone.
                None => break,
            },
            () = known.closed() => {
                if stop_if_unread(&state, &known) {
                    return;
                }
            }
        }
    }
    ended_by_itself(&state, &known);
}

/// Keep what the responder said of a service in `known`: a machine found
/// or changed, or one gone. `services` says which machine each service is.
fn heard(
    event: mdns_sd::ServiceEvent,
    known: &tokio::sync::watch::Sender<Known>,
    services: &mut BTreeMap<String, [u8; 8]>,
) {
    match event {
        mdns_sd::ServiceEvent::ServiceResolved(info) => found(&info, known, services),
        mdns_sd::ServiceEvent::ServiceRemoved(_, service) => {
            if let Some(fp) = services.remove(&service) {
                known.send_if_modified(|known| known.remove(&fp).is_some());
            }
        }
        _ => {}
    }
}

/// A service resolved: kept, if it is a machine a daemon could have
/// announced and there is room for it, under that service alone.
fn found(
    info: &mdns_sd::ResolvedService,
    known: &tokio::sync::watch::Sender<Known>,
    services: &mut BTreeMap<String, [u8; 8]>,
) {
    let Some(found) = resolved(info) else { return };
    let fp = found.record.fingerprint.0;
    let kept = known.send_if_modified(|known| {
        if !known.contains_key(&fp) && known.len() >= MAX_NEARBY {
            return false;
        }
        let changed = known.get(&fp) != Some(&found);
        if changed {
            known.insert(fp, found);
        }
        changed
    });
    if kept || known.borrow().contains_key(&fp) {
        // Under one service only: one it announced under
        // before (another name) no longer removes it.
        services.retain(|_, of| *of != fp);
        services.insert(info.get_fullname().to_string(), fp);
    }
}

/// Nothing reads `known` any more: stop the looking, and the responder
/// unless something is announced. Whether the looking is over.
fn stop_if_unread(state: &Weak<Mutex<MdnsState>>, known: &tokio::sync::watch::Sender<Known>) -> bool {
    let Some(state) = state.upgrade() else { return true };
    let mut s = state.lock().unwrap();
    // One may have begun to read it meanwhile.
    if known.receiver_count() == 0 {
        s.looking = None;
        if let Some(d) = &s.daemon {
            let _ = d.stop_browse(SERVICE);
        }
        s.stop();
        return true;
    }
    false
}

/// The looking ended by itself: every watch of it ends (`known` is let
/// go), and a responder that has gone is forgotten, so the next watch
/// or look starts a fresh one. One that only stopped telling this
/// looking (it fell too far behind) is told to stop it, and stops
/// unless something is announced.
fn ended_by_itself(state: &Weak<Mutex<MdnsState>>, known: &Arc<tokio::sync::watch::Sender<Known>>) {
    if let Some(state) = state.upgrade() {
        let mut s = state.lock().unwrap();
        if s.looking.as_ref().is_some_and(|l| Arc::ptr_eq(l, known)) {
            s.looking = None;
            s.revive();
            if let Some(d) = &s.daemon {
                let _ = d.stop_browse(SERVICE);
            }
            s.stop();
        }
    }
}
