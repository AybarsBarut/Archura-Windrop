// SPDX-License-Identifier: GPL-2.0-only
//! Peer discovery (`Looking`: mDNS browse, `/Discover` probing, WinRT BLE
//! beacon coordination) and outgoing transfer orchestration (`Sending` with
//! pre-`/Ask` retries).

use crate::beacon::Beacon;
use crate::engine::{Events, Incoming, Settings};
use crate::mdns::{Browser, QUERY_PERIOD};
use crate::netif;
use crate::receiver::SERVICE_TYPE;
use crate::sender::{self, DeliverError, Outcome, OutgoingFile, ProbeError, SendWatch};
use std::collections::{HashMap, HashSet};
use std::net::Ipv6Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_rustls::rustls::{pki_types::CertificateDer, ClientConfig};

pub const PEER_SILENCE: Duration = Duration::from_secs(20);
pub const PROBE_PAUSE: Duration = Duration::from_secs(2);
pub const UNWILLING_PAUSE: Duration = Duration::from_secs(10);
pub const DISCOVER_WARMUP_RETRY: Duration = Duration::from_millis(150);
pub const REPULSE_PROBE_WAIT: Duration = Duration::from_millis(3500);
/// Pause after the 1st, 2nd, 3rd and later /Discover that found nobody (#446).
pub const UNREACHABLE_BACKOFF: [Duration; 4] = [
    Duration::from_secs(2),
    Duration::from_secs(8),
    Duration::from_secs(20),
    Duration::from_secs(60),
];
pub const FOLLOW_DURATION: Duration = Duration::from_secs(15);
pub const BEACON_REPULSE_COOLDOWN: Duration = Duration::from_secs(15);
/// An iPhone that hears the wake signal answers within 3 to 5 s; one that missed it
/// can take over a minute. So a signal unanswered by now is sent again, this many times.
pub const WAKE_ANSWER_WAIT: Duration = Duration::from_secs(8);
pub const WAKE_RETRIES: u8 = 2;
const PEER_CHANGE_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_LOST_CERTS: usize = 32;
pub const POST_SEND_HOLD: Duration = Duration::from_secs(8);
pub const BEACON_YIELD_AFTER: Duration = Duration::from_secs(3);
pub const BEACON_RESUME_AFTER: Duration = Duration::from_secs(5);
const PRE_ASK_RETRY_WINDOW: Duration = Duration::from_secs(12);
const PRE_ASK_RETRY_WAIT: Duration = Duration::from_millis(1500);
const PRE_ASK_POST_REPULSE_GRACE: Duration = Duration::from_secs(4);
// Covers the full 12 s PRE_ASK_RETRY_WINDOW at 1.5 s cadence plus post-repulse grace.
const PRE_ASK_MAX_REFUSED_RETRIES: u32 = 12;
/// A send that keeps meeting a rotating local address gives up after this.
const ROTATION_SEND_DEADLINE: Duration = Duration::from_secs(35);
/// Wait for the new address to settle before trying again (#440).
pub const ROTATION_RETRY: Duration = Duration::from_millis(1800);

fn pre_ask_retry_wait(pulsed: bool) -> Duration {
    if pulsed { REPULSE_PROBE_WAIT } else { PRE_ASK_RETRY_WAIT }
}

fn extend_retry_deadline(
    current: Instant,
    now: Instant,
    pulsed: bool,
    hard_deadline: Instant,
) -> Instant {
    if !pulsed {
        return current.min(hard_deadline);
    }
    current
        .max(now + REPULSE_PROBE_WAIT + PRE_ASK_POST_REPULSE_GRACE)
        .min(hard_deadline)
}

/// Errors a connect gets when the local link-local address went away under it:
/// WSAEADDRNOTAVAIL, WSAENETUNREACH, WSAECONNABORTED, WSAEHOSTUNREACH, and the
/// POSIX ones for the same.
pub fn is_rotation_error(detail: &str) -> bool {
    const CODES: [&str; 7] = [
        "os error 10049",
        "os error 10051",
        "os error 10053",
        "os error 10065",
        "os error 99)",
        "os error 101)",
        "os error 113)",
    ];
    CODES.iter().any(|c| detail.contains(c)) || detail.contains("not valid in its context")
}

#[derive(Clone)]
struct Peer {
    address: Ipv6Addr,
    port: u16,
    name: Option<String>,
    model: Option<String>,
    route: sender::Route,
    // Opaque per-discovery handle. Never expose or persist the certificate.
    target_id: String,
    heard: Instant,
    verified_at: Option<Instant>,
    superseded: bool,
    certificate: Option<CertificateDer<'static>>,
    probing: bool,
    next_probe: Instant,
    shy: bool,
    fail_count: u32,
}

impl Peer {
    fn invalidate(&mut self, now: Instant) -> bool {
        let visible = self.name.take().is_some();
        self.model = None;
        self.target_id = format!("airdrop:{}", uuid::Uuid::new_v4());
        self.certificate = None;
        self.verified_at = None;
        self.superseded = false;
        self.probing = false;
        self.shy = false;
        self.fail_count = 0;
        self.next_probe = now;
        visible
    }

    fn refresh(
        &mut self,
        address: Ipv6Addr,
        port: u16,
        heard: Instant,
    ) -> (bool, Option<CertificateDer<'static>>) {
        let changed = (self.address, self.port) != (address, port);
        let returned = self.superseded && heard > self.heard;
        self.heard = heard;
        if !changed && !returned {
            return (false, None);
        }
        // Invalidate the old handle before probing, even if the old probe is in flight.
        self.address = address;
        self.port = port;
        let cert = self.certificate.take();
        (self.invalidate(heard), cert)
    }
}

struct SelectedPeer {
    key: String,
    endpoint: (Ipv6Addr, u16),
    certificate: CertificateDer<'static>,
    route: sender::Route,
}

struct Inner {
    peers: HashMap<String, Peer>,
    shy_said: usize,
    hold_until: HashMap<String, Instant>,
    // A held device can be waiting for /Ask, rotating or already finished.
    // Only real upload progress earns a short quiet interval.
    last_upload: Option<Instant>,
    beacon: Option<Arc<Beacon>>,
    beacon_held: bool,
    keep_beacon_during_transfer: bool,
    beacon_yield_suppressed: bool,
    last_receiving: Instant,
    last_repulse: Option<Instant>,
    /// When this search began: its beacon start was itself a fresh edge.
    began: Option<Instant>,
    /// When to see whether the wake signal of an opened window was answered, and
    /// how many more times it may be sent.
    wake_check_at: Option<Instant>,
    wake_answered: bool,
    wake_after_loss: bool,
    wake_retries: u8,
    lost_certs: HashSet<Vec<u8>>,
    /// This computer's address on the link, and a count of its rotations.
    own: Option<Ipv6Addr>,
    addr_gen: u64,
    // Retain weak handles so that cancelling a task cannot keep discovery quiet.
    transfers: HashMap<String, std::sync::Weak<SendWatch>>,
    pulse_gen: u64,
}

impl Inner {
    fn new() -> Self {
        Inner {
            peers: HashMap::new(),
            shy_said: 0,
            hold_until: HashMap::new(),
            last_upload: None,
            beacon: None,
            beacon_held: false,
            keep_beacon_during_transfer: false,
            beacon_yield_suppressed: false,
            last_receiving: Instant::now(),
            last_repulse: None,
            began: None,
            wake_check_at: None,
            wake_answered: false,
            wake_after_loss: false,
            wake_retries: 0,
            lost_certs: HashSet::new(),
            own: None,
            addr_gen: 0,
            transfers: HashMap::new(),
            pulse_gen: 0,
        }
    }

    fn want_beacon_held(&mut self, now: Instant, receiving_for: Option<Duration>) -> bool {
        let outbound = self.transfer_since();
        let sending = self.hold_until.values().any(|&t| now < t);
        let active_for = outbound
            .map(|s| now.saturating_duration_since(s))
            .into_iter()
            .chain(receiving_for)
            .max();
        if active_for.is_some() {
            self.last_receiving = now;
        }
        let want = if let Some(d) = active_for {
            self.beacon_held || self.beacon_yield_suppressed || d >= BEACON_YIELD_AFTER
        } else if sending {
            false
        } else if self.beacon_held || self.beacon_yield_suppressed {
            now.duration_since(self.last_receiving) < BEACON_RESUME_AFTER
        } else {
            false
        };
        if self.keep_beacon_during_transfer {
            if want && !self.beacon_yield_suppressed {
                self.beacon_yield_suppressed = true;
                log::info!("Bluetooth beacon kept active while transferring (board coex policy)");
            } else if !want && self.beacon_yield_suppressed {
                self.beacon_yield_suppressed = false;
                log::info!("Bluetooth beacon transfer quiet window ended");
            }
            return false;
        }
        self.beacon_yield_suppressed = false;
        want
    }

    fn transfer_since(&self) -> Option<Instant> {
        self.transfers.values().filter_map(|w| w.upgrade()?.upload_started.get().copied()).min()
    }

    fn uploading(&self, now: Instant) -> bool {
        self.transfer_since().is_some() ||
            self.last_upload.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(750))
    }

    fn probe_budget(&self, now: Instant, incoming: bool) -> usize {
        if incoming || self.uploading(now) { return 0; }
        let limit: usize = if crate::control::pressure() { 1 }
            else if self.transfers.is_empty() { 4 } else { 2 };
        limit.saturating_sub(self.peers.values().filter(|p| p.probing).count())
    }

    fn endpoint(&self, certificate: &CertificateDer<'_>) -> Option<(Ipv6Addr, u16)> {
        self.peers.values()
            .filter(|p| !p.superseded && p.certificate.as_ref() == Some(certificate))
            .max_by_key(|p| (crate::control::confidence(p.heard.elapsed(), p.fail_count, p.shy, true), p.heard))
            .map(|p| (p.address, p.port))
    }

    /// Returns a matching receiver endpoint if it moved to a new `(address, port)`
    /// or was freshly re-verified via `/Discover` after `since` (e.g. reopened on
    /// the same port after a BLE repulse).
    fn fresh_endpoint(
        &self,
        certificate: &CertificateDer<'_>,
        failed: (Ipv6Addr, u16),
        since: Instant,
    ) -> Option<(Ipv6Addr, u16)> {
        self.peers.values()
            .filter(|p| {
                !p.superseded
                    && p.certificate.as_ref() == Some(certificate)
                    && ((p.address, p.port) != failed || p.verified_at.is_some_and(|t| t > since))
            })
            .max_by_key(|p| (crate::control::confidence(p.heard.elapsed(), p.fail_count, p.shy, true), p.heard))
            .map(|p| (p.address, p.port))
    }

    // Probe completion order can differ from the order of mDNS announcements.
    // Keep the silent address as a tombstone until it expires or announces again.
    fn publish(&mut self, key: &str, identity: sender::ReceiverIdentity, events: &Events) {
        let heard = self.peers[key].heard;
        let previous = self.peers.iter()
            .find(|(k, p)| k.as_str() != key && p.certificate.as_ref() == Some(&identity.certificate))
            .map(|(k, p)| (k.clone(), p.heard));
        if let Some((old, last)) = previous {
            if last >= heard {
                self.peers.get_mut(key).unwrap().superseded = true;
                return;
            }
            let p = self.peers.get_mut(&old).unwrap();
            p.superseded = true;
            p.name = None;
            p.certificate = None;
            p.verified_at = None;
            events.say("peer_gone", serde_json::json!({"id": old, "superseded": true}));
        }
        let cleared_loss = !self.lost_certs.is_empty()
            && self.lost_certs.remove(identity.certificate.as_ref())
            && self.lost_certs.is_empty();
        if cleared_loss {
            self.wake_after_loss = false;
        }
        let p = self.peers.get_mut(key).unwrap();
        p.certificate = Some(identity.certificate);
        p.verified_at = Some(Instant::now());
        p.name = Some(identity.name);
        p.model = identity.model;
        p.route = identity.route;
        // A newly resolved receiver can answer this wake. A Mac may be
        // continuously discoverable even while the phone is asleep.
        if !p.model.as_deref().is_some_and(|model| model.contains("Mac")) {
            self.wake_answered = true;
        }
        events.say("peer", serde_json::json!({
            "id": key, "targetId": p.target_id, "name": p.name,
            "model": p.model, "address": p.address.to_string(),
        }));
    }

    fn has_pending_peer(&self) -> bool {
        self.peers.values().any(|p| !p.superseded && p.name.is_none())
    }

    fn record_lost_cert(&mut self, cert: Option<CertificateDer<'static>>) {
        if self.beacon.as_ref().is_some_and(|b| !b.on) || self.lost_certs.len() >= MAX_LOST_CERTS {
            return;
        }
        if let Some(cert) = cert {
            self.lost_certs.insert(cert.as_ref().to_vec());
        }
    }

    fn remove_peer(&mut self, key: &str) -> bool {
        let Some(p) = self.peers.remove(key).filter(|p| p.name.is_some()) else {
            return false;
        };
        self.record_lost_cert(p.certificate);
        true
    }

    fn probe_is_current(
        &self,
        addr_gen: u64,
        key: &str,
        target_id: &str,
        address: Ipv6Addr,
        port: u16,
    ) -> bool {
        self.addr_gen == addr_gen
            && self.peers.get(key).is_some_and(|p| {
                p.target_id == target_id && p.address == address && p.port == port && !p.superseded
            })
    }

    fn observe_epoch(&mut self, seen: &mut Option<u64>, epoch: u64, now: Instant) -> bool {
        if seen.replace(epoch).is_some_and(|old| old != epoch) {
            self.note_external_repulse(now);
            return true;
        }
        false
    }

    fn note_external_repulse(&mut self, now: Instant) {
        self.last_repulse = Some(now);
        self.lost_certs.clear();
        if self.wake_after_loss
            || (self.wake_retries == 1
                && self.peers.values().any(|p| p.name.is_some())
                && !self.has_pending_peer())
        {
            self.wake_after_loss = false;
            self.wake_retries = 0;
            self.wake_check_at = None;
        }
    }

    fn take_external_repulse(&mut self, now: Instant) -> Option<Arc<Beacon>> {
        if self.beacon_held
            || self.beacon_yield_suppressed
            || self
                .last_repulse
                .is_some_and(|t| now.duration_since(t) < BEACON_REPULSE_COOLDOWN)
        {
            return None;
        }
        let b = self.beacon.clone().filter(|b| b.on)?;
        self.note_external_repulse(now);
        Some(b)
    }

    fn take_pre_nrpa_repulse(&mut self, now: Instant, due: bool) -> Option<Arc<Beacon>> {
        let active_send = self.transfers.values().any(|w| w.strong_count() > 0);
        if !due || active_send || self.uploading(now) || self.hold_until.values().any(|&t| now < t) {
            return None;
        }
        self.take_external_repulse(now)
    }

    // Existing clients pass a peer id (usually an AWDL address). Callers
    // retaining a selection across events can pass the event's targetId in
    // the same field, so an expired selection fails even on older engines.
    fn selected(&self, id: &str) -> Option<SelectedPeer> {
        let (key, peer) = if id.starts_with("airdrop:") {
            self.peers.iter().find(|(_, p)| p.target_id == id)?
        } else {
            self.peers.get_key_value(id)?
        };
        Some(SelectedPeer {
            key: key.clone(),
            endpoint: (peer.address, peer.port),
            route: peer.route.clone(),
            certificate: peer.certificate.clone()?,
        })
    }

    /// A window opened while the search was still on (it lasts 90 s after the last
    /// one closed). An iPhone answers a beacon that appears, not one that stays: one
    /// that slept meanwhile needs a new edge. Never right after the search began,
    /// and never during a send.
    fn may_wake_again(&self, now: Instant) -> bool {
        !self.uploading(now) && !self.hold_until.values().any(|&t| now < t)
            && self.began.is_some_and(|t| now.duration_since(t) >= BEACON_REPULSE_COOLDOWN)
    }

    fn set_beacon(&mut self, beacon: Arc<Beacon>) -> Option<u64> {
        let epoch = beacon.on.then(|| beacon.epoch());
        if epoch.is_some() {
            self.expect_answer(Instant::now());
        } else {
            self.lost_certs.clear();
        }
        self.beacon = Some(beacon);
        epoch
    }

    /// The user opened a window, or came back to one, and a wake signal went out.
    fn expect_answer(&mut self, now: Instant) {
        self.wake_check_at = Some(now + WAKE_ANSWER_WAIT);
        self.wake_answered = false;
        self.wake_retries = WAKE_RETRIES;
        self.wake_after_loss = false;
        self.lost_certs.clear();
    }

    // An expired phone or a newly seen address can need a fresh edge long
    // after the window opened. Coalesce address churn and never poll forever.
    fn peer_change(&mut self, now: Instant, lost_named: bool) {
        let has_named = self.peers.values().any(|p| p.name.is_some());
        if !has_named && !lost_named {
            return;
        }
        if self.wake_retries != 0 {
            self.wake_after_loss |= lost_named;
            return;
        }
        let due = now + BEACON_REPULSE_COOLDOWN;
        self.wake_check_at = Some(
            self.last_repulse
                .map_or(due, |t| due.max(t + PEER_CHANGE_COOLDOWN)),
        );
        self.wake_retries = 1;
        self.wake_after_loss = lost_named;
    }

    /// One named receiver can be an always-on Mac. Allow one extra edge
    /// per search even if a sleeping phone has not appeared in mDNS yet.
    fn wake_unanswered(&mut self, now: Instant) -> bool {
        let Some(check) = self.wake_check_at else { return false };
        if self.wake_retries == 0 || now < check {
            return false;
        }
        let busy = self.beacon_held
            || self.beacon_yield_suppressed
            || self.hold_until.values().any(|&t| now < t);
        if busy {
            if !self.wake_after_loss {
                self.wake_retries = 0;
            }
            return false;
        }
        let answered = self.peers.values().any(|p| p.name.is_some());
        let pending = self.has_pending_peer();
        let resolved = self.wake_answered || self.wake_retries < WAKE_RETRIES;
        if answered && !pending && !self.wake_after_loss && resolved {
            self.wake_retries = 0;
            return false;
        }
        // Space mixed-list pulses out, including after a manual refresh.
        let wait = if answered { BEACON_REPULSE_COOLDOWN } else { WAKE_ANSWER_WAIT };
        if answered && self.wake_retries == WAKE_RETRIES && now < check + (wait - WAKE_ANSWER_WAIT) {
            return false;
        }
        if self.last_repulse.is_some_and(|t| now < t + wait) {
            return false;
        }
        self.wake_retries -= 1;
        self.wake_after_loss = false;
        self.lost_certs.clear();
        // Keep the proven first wake delay. Give a silent room longer on
        // the second attempt; a receiver already seen keeps the short delay.
        let multiplier = if self.peers.is_empty() { 2 } else { 1 };
        self.wake_check_at = Some(now + WAKE_ANSWER_WAIT * multiplier);
        true
    }
}

pub struct Looking {
    events: Arc<Events>,
    tls: Arc<ClientConfig>,
    incoming: Arc<Incoming>,
    fixed: Option<HashMap<String, (Ipv6Addr, u16)>>,
    wanted: Arc<AtomicBool>,
    scope: Option<u32>,
    inner: Arc<Mutex<Inner>>,
    stop_tx: Option<watch::Sender<bool>>,
    task: Option<JoinHandle<()>>,
}

impl Looking {
    pub fn new(
        events: Arc<Events>,
        tls: Arc<ClientConfig>,
        incoming: Arc<Incoming>,
        fixed: Option<HashMap<String, (Ipv6Addr, u16)>>,
    ) -> Self {
        Looking {
            events,
            tls,
            incoming,
            fixed,
            wanted: Arc::new(AtomicBool::new(false)),
            scope: None,
            inner: Arc::new(Mutex::new(Inner::new())),
            stop_tx: None,
            task: None,
        }
    }

    fn peer(&self, certificate: &CertificateDer<'_>) -> Option<(Ipv6Addr, u16)> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).endpoint(certificate)
    }

    pub fn keep_alive(&self, key: &str, dur: Duration) {
        if key.is_empty() {
            return;
        }
        let deadline = Instant::now() + dur;
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let entry = g.hold_until.entry(key.to_string()).or_insert(deadline);
        if deadline > *entry {
            *entry = deadline;
        }
    }

    pub fn set_keep_beacon_during_transfer(&self, keep: bool) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.keep_beacon_during_transfer = keep;
        if !keep {
            g.beacon_yield_suppressed = false;
        }
    }

    /// The local address rotated on the same interface (#440): the browser
    /// filters the new one out, probes cut short by it start over, and the
    /// unnamed peers are asked again at once.
    pub fn local_address_changed(&self, address: Ipv6Addr) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.own == Some(address) {
            return;
        }
        g.own = Some(address);
        g.addr_gen += 1;
        let now = Instant::now();
        for p in g.peers.values_mut() {
            if p.name.is_none() {
                p.fail_count = 0;
                p.next_probe = now;
            }
        }
    }

    pub(crate) fn resumed(&self) {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.addr_gen = g.addr_gen.wrapping_add(1);
            g.began = Some(Instant::now());
        }
        forget_failures(&self.inner);
    }

    pub fn addr_gen(&self) -> u64 {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).addr_gen
    }

    pub fn release_hold(&self, key: &str) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).hold_until.remove(key);
    }

    /// Evicts a peer's cached certificate when `/Ask` saw a different leaf cert
    /// than `/Discover` (#546), so `reconcile` immediately re-probes the address.
    pub fn invalidate_certificate(&self, key: &str, stale: &CertificateDer<'_>) -> bool {
        let gone = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(p) = g.peers.get_mut(key) else {
                return false;
            };
            if p.certificate.as_ref() != Some(stale) {
                return false;
            }
            p.invalidate(Instant::now())
        };
        if gone {
            self.events.say("peer_gone", serde_json::json!({"id": key}));
        }
        gone
    }

    pub fn repulse_beacon(&self, reason: &str) -> bool {
        if self.incoming.busy() { return false; }
        let beacon = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.transfer_since().is_some() {
                return false;
            }
            let Some(b) = g.take_external_repulse(Instant::now()) else {
                return false;
            };
            b
        };
        if beacon.repulse() {
            forget_failures(&self.inner);
            log::info!("Bluetooth beacon re-pulsed ({reason})");
            true
        } else {
            false
        }
    }

    pub async fn link(&mut self, scope: Option<u32>) {
        self.halt().await;
        self.scope = scope;
        if scope.is_some() && self.wanted.load(Ordering::Acquire) {
            self.begin();
        }
    }

    pub async fn look(&mut self, on: bool) {
        if on == self.wanted.load(Ordering::Acquire) {
            if on
                && self.inner.lock().unwrap_or_else(|e| e.into_inner()).may_wake_again(Instant::now())
                && self.repulse_beacon("look_again")
            {
                self.inner.lock().unwrap_or_else(|e| e.into_inner()).expect_answer(Instant::now());
            }
            return;
        }
        self.wanted.store(on, Ordering::Release);
        if on {
            if self.scope.is_some() {
                self.begin();
            }
        } else {
            self.halt().await;
        }
    }

    fn begin(&mut self) {
        let Some(scope) = self.scope else { return };
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).began = Some(Instant::now());
        let (stop_tx, stop_rx) = watch::channel(false);
        self.stop_tx = Some(stop_tx);
        let events = self.events.clone();
        let tls = self.tls.clone();
        let incoming = self.incoming.clone();
        let fixed = self.fixed.clone();
        let inner = self.inner.clone();
        self.task = Some(tokio::spawn(async move {
            run_looking(scope, stop_rx, events, tls, incoming, fixed, inner).await;
        }));
    }

    async fn halt(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(true);
            if let Some(t) = self.task.take() {
                let mut t = t;
                if tokio::time::timeout(Duration::from_secs(3), &mut t).await.is_err() {
                    t.abort();
                    let _ = t.await;
                }
            }
            // A cancelled or panicked browser never reaches its normal epilogue.
            release_search_beacon(&self.inner).await;
            let named: Vec<String> = {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let list: Vec<String> = g
                    .peers
                    .iter()
                    .filter(|(_, p)| p.name.is_some())
                    .map(|(k, _)| k.clone())
                    .collect();
                g.peers.clear();
                g.shy_said = 0;
                list
            };
            for key in named {
                self.events.say("peer_gone", serde_json::json!({"id": key}));
            }
            self.events.say("unwilling", serde_json::json!({"count": 0}));
            self.events.say("looking", serde_json::json!({"on": false}));
        }
    }
}

fn say_shy(events: &Events, inner: &Arc<Mutex<Inner>>, shy: usize) {
    let changed = {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        if shy != g.shy_said {
            g.shy_said = shy;
            true
        } else {
            false
        }
    };
    if changed {
        events.say("unwilling", serde_json::json!({"count": shy}));
    }
}

fn yield_beacon(inner: &Arc<Mutex<Inner>>, incoming: &Incoming) {
    let now = Instant::now();
    let since = incoming.receiving_for();
    let (beacon, want) = {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        let want = g.want_beacon_held(now, since);
        let Some(b) = g.beacon.clone() else { return };
        if want == g.beacon_held {
            return;
        }
        (b, want)
    };
    if beacon.hold(want) {
        inner.lock().unwrap_or_else(|e| e.into_inner()).beacon_held = want;
        log::info!(
            "Bluetooth beacon {}",
            if want { "paused while transferring" } else { "resumed" }
        );
    }
}

fn rotate_before_nrpa(inner: &Arc<Mutex<Inner>>) -> bool {
    let now = Instant::now();
    let beacon = {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        let due = g.beacon.as_ref().is_some_and(|b| b.needs_pre_nrpa_rotation(now));
        g.take_pre_nrpa_repulse(now, due)
    };
    if beacon.is_some_and(|b| b.repulse()) {
        log::info!("Bluetooth beacon rotating before NRPA expiry");
        return true;
    }
    false
}

/// Retry a bounded search or a change to the peer list.
fn wake_again_unanswered(inner: &Arc<Mutex<Inner>>) {
    let now = Instant::now();
    let beacon = {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(b) = g.beacon.clone().filter(|b| b.on) else { return };
        if !g.wake_unanswered(now) {
            return;
        }
        g.last_repulse = Some(now);
        b
    };
    if beacon.repulse() {
        forget_failures(inner);
        log::info!("Bluetooth beacon re-pulsed (no_answer)");
    }
}

async fn run_looking(
    scope: u32,
    mut stop_rx: watch::Receiver<bool>,
    events: Arc<Events>,
    tls: Arc<ClientConfig>,
    incoming: Arc<Incoming>,
    fixed: Option<HashMap<String, (Ipv6Addr, u16)>>,
    inner: Arc<Mutex<Inner>>,
) {
    if let Some(fixed_peers) = fixed {
        let fixed_peers = fixed_peers.into_iter().map(|(k, (a, p))| (k, (a, p, Instant::now()))).collect();
        events.say("looking", serde_json::json!({"on": true, "beacon": false, "why": "test receivers"}));
        loop {
            reconcile(&fixed_peers, &incoming, scope, &stop_rx, &events, &tls, &inner);
            tokio::select! {
                _ = tokio::time::sleep(QUERY_PERIOD) => {}
                _ = stop_rx.changed() => break,
            }
        }
        return;
    }

    // WinRT startup can take several seconds. It must not serialize opening
    // the multicast sockets or processing peers that are already advertising.
    let mut starting = tokio::task::spawn_blocking(|| Arc::new(Beacon::acquire(true)));
    let own = netif::link_local_address(scope);
    inner.lock().unwrap_or_else(|e| e.into_inner()).own = own;
    let Some(mut browser) = crate::mdns::open_when_ready(&mut stop_rx, || {
        let cur_own = netif::link_local_address(scope).or(own);
        if cur_own != own {
            inner.lock().unwrap_or_else(|e| e.into_inner()).own = cur_own;
        }
        Browser::new(SERVICE_TYPE, scope, cur_own)
    }).await else { return };

    let mut awaiting_beacon = true;
    let mut seen_beacon_epoch: Option<u64> = None;
    let mut retry_beacon = None::<Instant>;
    let mut beacon_failures = 0u32;
    let mut beacon_queued = false;
    let mut seen_pulse = 0;
    let mut reverse_hints = incoming.reverse_hint.subscribe();
    let mut last_direct = None::<Instant>;
    loop {
        let (own_now, uploading, pulse) = {
            let g = inner.lock().unwrap_or_else(|e| e.into_inner());
            (g.own, g.uploading(Instant::now()), g.pulse_gen)
        };
        if let Some(a) = own_now.filter(|a| Some(*a) != browser.own()) {
            let old = browser.own();
            browser.set_own(a, old);
        }
        if seen_pulse != pulse {
            seen_pulse = pulse;
            browser.reset_pacing();
        }
        let bulk = uploading || incoming.receiving_for().is_some();
        if !bulk && !awaiting_beacon && retry_beacon.is_some_and(|t| Instant::now() >= t) {
            starting = tokio::task::spawn_blocking(|| Arc::new(Beacon::acquire(true)));
            awaiting_beacon = true;
            retry_beacon = None;
        }
        tokio::select! {
            result = &mut starting, if awaiting_beacon => {
                awaiting_beacon = false;
                let (on, reason) = match result {
                    Ok(beacon) => {
                        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                        let status = (beacon.on, beacon.said.clone());
                        seen_beacon_epoch = g.set_beacon(beacon);
                        status
                    }
                    Err(_) => (false, "beacon unavailable".to_string()),
                };
                let waiting = !on && crate::beacon::waits_for_room(&reason);
                events.say("looking", serde_json::json!({"on": true, "beacon": on, "waiting": waiting, "why": reason}));
                if on {
                    beacon_failures = 0;
                    browser.reset_pacing();
                } else {
                    beacon_failures = (beacon_failures + 1).min(4);
                    // The client makes room for the beacon on hearing this (#760).
                    let pause = if waiting && beacon_failures == 1 { 3 } else { 5 << beacon_failures };
                    retry_beacon = Some(Instant::now() + Duration::from_secs(pause));
                }
                continue;
            }
            _ = browser.poll_during_transfer(bulk) => {}
            _ = stop_rx.changed() => break,
        }
        if *stop_rx.borrow() {
            break;
        }
        let restarted = {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            let epoch = g.beacon.as_ref().filter(|b| b.on).map(|b| b.epoch());
            epoch.is_some_and(|e| g.observe_epoch(&mut seen_beacon_epoch, e, Instant::now()))
        };
        if restarted {
            seen_pulse = forget_failures(&inner);
            browser.reset_pacing();
        }
        let queued = inner.lock().unwrap_or_else(|e| e.into_inner()).beacon.as_ref().is_some_and(|b| b.queued());
        if queued != beacon_queued {
            beacon_queued = queued;
            events.say("looking", serde_json::json!({"on": true, "beacon": !queued, "waiting": queued,
                "why": if queued { "waiting for a free Bluetooth advertisement" } else { "" }}));
        }
        // #431: an interface that stopped working lists nobody; its old peers
        // go away instead of being probed over a dead link.
        let located: HashMap<String, (Ipv6Addr, u16, Instant)> = if browser.link_faulted() {
            HashMap::new()
        } else {
            browser
                .instances
                .recent_devices(PEER_SILENCE)
                .into_iter()
                .map(|(a, (heard, p))| (a.to_string(), (a, p, heard)))
                .collect()
        };
        // #694: a phone can reach our listener while multicast discovery is
        // silent. Ask for its service, not its ephemeral TCP source port.
        // Only normal mDNS records and /Discover may populate the radar.
        if let Ok((peer, at)) = reverse_hints.try_recv() {
            if located.is_empty() && !uploading && !incoming.busy() && !browser.link_faulted()
                && at.elapsed() < Duration::from_secs(2)
                && last_direct.is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
            {
                last_direct = Some(Instant::now());
                browser.ask_recent_sender(peer).await;
            }
        }
        reconcile(&located, &incoming, scope, &stop_rx, &events, &tls, &inner);
        yield_beacon(&inner, &incoming);
        if !uploading && !incoming.busy() {
            if rotate_before_nrpa(&inner) {
                seen_pulse = forget_failures(&inner);
                browser.reset_pacing();
            }
            wake_again_unanswered(&inner);
        }
    }
    release_search_beacon(&inner).await;
}

// Taking the lease makes normal shutdown and the abort fallback idempotent.
async fn release_search_beacon(inner: &Arc<Mutex<Inner>>) {
    let (held, beacon) = {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        let held = std::mem::take(&mut g.beacon_held);
        g.beacon_yield_suppressed = false;
        g.lost_certs.clear();
        g.wake_retries = 0;
        g.wake_after_loss = false;
        g.wake_answered = false;
        g.wake_check_at = None;
        g.began = None;
        (held, g.beacon.take())
    };
    if let Some(b) = beacon {
        tokio::task::spawn_blocking(move || {
            if held { b.hold(false); }
            drop(b);
        }).await.ok();
    }
}

fn reconcile(
    located: &HashMap<String, (Ipv6Addr, u16, Instant)>,
    incoming: &Arc<Incoming>,
    scope: u32,
    stop_rx: &watch::Receiver<bool>,
    events: &Arc<Events>,
    tls: &Arc<ClientConfig>,
    inner: &Arc<Mutex<Inner>>,
) {
    let now = Instant::now();
    let receiving = incoming.busy();
    let (gone, probes, shy) = {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        g.hold_until.retain(|_, &mut t| now < t);
        let held_keys: Vec<String> = g.hold_until.keys().cloned().collect();
        let mut effective = located.clone();
        for k in held_keys {
            if let std::collections::hash_map::Entry::Vacant(e) = effective.entry(k) {
                if let Some(p) = g.peers.get(e.key()) {
                    e.insert((p.address, p.port, p.heard));
                }
            }
        }
        let gone_keys: Vec<String> = g
            .peers
            .keys()
            .filter(|k| !effective.contains_key(*k))
            .cloned()
            .collect();
        let mut gone = Vec::new();
        for k in gone_keys {
            if g.remove_peer(&k) {
                gone.push(k);
            }
        }
        let budget = g.probe_budget(now, receiving);
        let mut probes = Vec::new();
        let mut added = false;
        for (key, &(address, port, heard)) in &effective {
            let p = g.peers.entry(key.clone()).or_insert_with(|| {
                added = true;
                Peer {
                    address,
                    port,
                    name: None,
                    model: None,
                    route: sender::Route::default(),
                    target_id: format!("airdrop:{}", uuid::Uuid::new_v4()),
                    heard,
                    verified_at: None,
                    superseded: false,
                    certificate: None,
                    probing: false,
                    next_probe: now,
                    shy: false,
                    fail_count: 0,
                }
            });
            let (lost_named, cert) = p.refresh(address, port, heard);
            if budget > 0 && !p.superseded && p.name.is_none() && !p.probing && now >= p.next_probe {
                probes.push((key.clone(), p.target_id.clone(), address, port));
            }
            if lost_named {
                g.record_lost_cert(cert);
                gone.push(key.clone());
            }
        }
        // Oldest due first within each class. Do not mark an unscheduled
        // candidate as probing: it must be eligible on the next tick.
        probes.sort_unstable_by_key(|(key, ..)| {
            let p = &g.peers[key];
            let score = crate::control::confidence(now.saturating_duration_since(p.heard), p.fail_count, p.shy, false);
            // An ageing bonus bounds starvation even under continuous new arrivals.
            let waited = now.saturating_duration_since(p.next_probe).as_secs().min(60) as u32;
            (!g.hold_until.contains_key(key), std::cmp::Reverse(score + waited * 8), p.next_probe)
        });
        probes.truncate(budget);
        for (key, ..) in &probes {
            if let Some(p) = g.peers.get_mut(key) { p.probing = true; }
        }
        if added || !gone.is_empty() {
            g.peer_change(now, !gone.is_empty());
        }
        let shy = g.peers.values().filter(|p| p.shy).count();
        (gone, probes, shy)
    };

    for key in gone {
        events.say("peer_gone", serde_json::json!({"id": key}));
    }
    say_shy(events, inner, shy);

    for (key, target_id, addr, port) in probes {
        let events = events.clone();
        let tls = tls.clone();
        let inner = inner.clone();
        let stop = stop_rx.clone();
        let incoming = incoming.clone();
        tokio::spawn(async move {
            let mut cancel = stop.clone();
            tokio::select! {
                _ = cancel.wait_for(|v| *v) => (),
                _ = probe_peer(key, target_id, addr, port, scope, stop, events, tls, inner, incoming) => (),
            }
        });
    }
}

/// How long to leave a peer before the next /Discover, and the failure count
/// behind it: unanswered probes back off, anything else starts over.
fn probe_pause(p: &mut Peer, found: bool, shy: bool, pulsed: bool) -> Duration {
    if found || shy || pulsed {
        p.fail_count = 0;
        return if found {
            PROBE_PAUSE
        } else if shy {
            UNWILLING_PAUSE
        } else {
            // Past the 2.5 s Bluetooth-off gap of a re-pulse.
            REPULSE_PROBE_WAIT
        };
    }
    p.fail_count = p.fail_count.saturating_add(1);
    let i = (p.fail_count as usize - 1).min(UNREACHABLE_BACKOFF.len() - 1);
    UNREACHABLE_BACKOFF[i]
}

/// A fresh Bluetooth pulse wakes every receiver: probe unnamed peers soon again.
fn forget_failures(inner: &Arc<Mutex<Inner>>) -> u64 {
    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
    g.pulse_gen = g.pulse_gen.wrapping_add(1);
    let due = Instant::now() + REPULSE_PROBE_WAIT;
    for p in g.peers.values_mut() {
        if p.name.is_none() {
            p.fail_count = 0;
            p.next_probe = p.next_probe.min(due);
        }
    }
    g.pulse_gen
}

#[allow(clippy::too_many_arguments)]
async fn probe_peer(
    key: String,
    target_id: String,
    address: Ipv6Addr,
    port: u16,
    scope: u32,
    stop_rx: watch::Receiver<bool>,
    events: Arc<Events>,
    tls: Arc<ClientConfig>,
    inner: Arc<Mutex<Inner>>,
    incoming: Arc<Incoming>,
) {
    // iOS sharingd often drops the first /Discover right after a BLE wake and
    // answers a second TLS connection within ~100 ms (patch-engine.py: fast
    // /Discover warmup retry).
    let gens_of = |inner: &Arc<Mutex<Inner>>| {
        let g = inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.addr_gen, g.pulse_gen)
    };
    let (mut addr_gen, pulse_gen) = gens_of(&inner);
    let mut res = sender::receiver_identity(address, port, scope, tls.clone()).await;
    if let Err(ProbeError::Unreachable { phase, detail, .. }) = &res {
        let warmup = matches!(*phase, "tls" | "http") && detail.starts_with(sender::DROPPED);
        // The local address rotated under the probe (#440): try once more on the new one.
        let rotated = gens_of(&inner).0 != addr_gen || (*phase == "tcp" && is_rotation_error(detail));
        if !*stop_rx.borrow() && (warmup || rotated) {
            let wait = if rotated { ROTATION_RETRY } else { DISCOVER_WARMUP_RETRY };
            log::info!(
                "a receiver at {address} hit {} on /Discover; retrying in {} ms",
                if rotated { "local address rotation" } else { "warmup drop" },
                wait.as_millis()
            );
            let mut stop = stop_rx.clone();
            let stopped = tokio::select! {
                _ = tokio::time::sleep(wait) => false,
                _ = stop.wait_for(|s| *s) => true,
            };
            let quiet = inner.lock().unwrap_or_else(|e| e.into_inner()).uploading(Instant::now());
            if !stopped && !incoming.busy() && !quiet {
                addr_gen = gens_of(&inner).0;
                res = sender::receiver_identity(address, port, scope, tls).await;
            }
        }
    }
    let mut pulsed = false;
    let (found, is_shy, should_repulse) = match res {
        Ok(Some(identity)) => (Some(identity), false, false),
        Ok(None) => (None, true, false),
        Err(ProbeError::Unwilling(e)) => {
            log::info!("a receiver at {address} refuses this computer: {e}");
            (None, true, false)
        }
        Err(ProbeError::Unreachable { kind, detail, .. }) => {
            if kind == std::io::ErrorKind::PermissionDenied {
                // WSAEACCES (10013): this PC itself refused the connection (#786).
                log::warn!("a receiver at {address} does not answer yet: {detail}; this PC refused the connection itself, usually because of security software, a VPN or a firewall rule");
            } else {
                log::info!("a receiver at {address} does not answer yet: {detail}");
            }
            let refused = kind == std::io::ErrorKind::ConnectionRefused;
            (None, false, refused)
        }
    };
    if should_repulse && !incoming.busy() && !*stop_rx.borrow() {
        let beacon = {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let current = g.probe_is_current(addr_gen, &key, &target_id, address, port);
            if current && !g.uploading(now) {
                g.take_external_repulse(now)
            } else {
                None
            }
        };
        if beacon.is_some_and(|b| b.repulse()) {
            forget_failures(&inner);
            pulsed = true;
            log::info!("Bluetooth beacon re-pulsed (refused)");
        }
    }
    {
        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
        let stopped = *stop_rx.borrow();
        let g_addr_gen = g.addr_gen;
        let pulse_advanced = g.pulse_gen != pulse_gen;
        // An old probe can finish after the address has been rediscovered.
        if let Some(p) = g.peers.get_mut(&key).filter(|p| p.target_id == target_id) {
            p.probing = false;
            if g_addr_gen != addr_gen {
                // Even a successful late response belongs to the old generation.
                p.shy = false;
                // The address rotated while this probe ran: it proves nothing.
                p.fail_count = 0;
                p.next_probe = Instant::now();
            } else {
                p.shy = is_shy;
                // If another task fired a BLE repulse while this probe was in
                // flight, do not clobber forget_failures() with backoff.
                let effective_pulsed = pulsed || (found.is_none() && !is_shy && pulse_advanced);
                p.next_probe = Instant::now() + probe_pause(p, found.is_some(), is_shy, effective_pulsed);
            }
            if let Some(identity) = found.filter(|_| g_addr_gen == addr_gen) {
                if !stopped && p.address == address && p.port == port {
                    g.publish(&key, identity, &events);
                }
            }
        }
    }
}

pub struct Sending {
    events: Arc<Events>,
    settings: Settings,
    looking: Arc<tokio::sync::Mutex<Looking>>,
    tls: Arc<ClientConfig>,
    watches: Arc<Mutex<HashMap<String, Arc<SendWatch>>>>,
    slots: Arc<tokio::sync::Semaphore>,
    lanes: Mutex<HashMap<Vec<u8>, std::sync::Weak<tokio::sync::Semaphore>>>,
}

impl Sending {
    pub fn new(
        events: Arc<Events>,
        settings: Settings,
        looking: Arc<tokio::sync::Mutex<Looking>>,
        tls: Arc<ClientConfig>,
    ) -> Self {
        Sending {
            events,
            settings,
            looking,
            tls,
            watches: Arc::new(Mutex::new(HashMap::new())),
            slots: Arc::new(tokio::sync::Semaphore::new(2)),
            lanes: Mutex::new(HashMap::new()),
        }
    }

    pub async fn start(
        &self,
        key: String,
        peer_key: String,
        paths: Vec<String>,
        scope: Option<u32>,
        urls: Option<Vec<String>>,
        file_icon: Option<Vec<u8>>,
    ) {
        let fail = |reason: &str, detail: Option<&str>| {
            self.events.say(
                "send",
                serde_json::json!({"id": key, "state": "failed", "reason": reason, "detail": detail}),
            );
        };
        let Some(scope) = scope else {
            fail("gone", None);
            return;
        };
        let selected = {
            let l = self.looking.lock().await;
            let g = l.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.selected(&peer_key)
        };
        let Some(SelectedPeer { key: peer_key, endpoint: peer, certificate, route }) = selected else {
            fail("gone", None);
            return;
        };
        // A per-certificate FIFO follows a receiver across address changes.
        // Never let a second job for that receiver occupy a global slot.
        let lane = {
            let mut lanes = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
            lanes.retain(|_, v| v.strong_count() > 0);
            let weak = lanes.entry(certificate.as_ref().to_vec()).or_default();
            weak.upgrade().unwrap_or_else(|| {
                let lane = Arc::new(tokio::sync::Semaphore::new(1));
                *weak = Arc::downgrade(&lane);
                lane
            })
        };
        let upload_state = self.looking.lock().await.inner.clone();
        let pk_cb = peer_key.clone();
        let watch = SendWatch::new(
            self.events.clone(),
            key.clone(),
            0,
            certificate,
            Box::new(move || {
                let now = Instant::now();
                let mut g = upload_state.lock().unwrap_or_else(|e| e.into_inner());
                g.last_upload = Some(now);
                let until = now + Duration::from_secs(6);
                let held = g.hold_until.entry(pk_cb.clone()).or_insert(until);
                *held = (*held).max(until);
            }),
        );
        let _ = watch.route.set(route);
        {
            let mut jobs = self.watches.lock().unwrap_or_else(|e| e.into_inner());
            if jobs.contains_key(&key) { return; }
            if jobs.len() >= 32 {
                drop(jobs);
                fail("busy", Some("outgoing queue full"));
                return;
            }
            jobs.insert(key.clone(), watch.clone());
        }
        let slots = self.slots.clone();

        let looking = self.looking.clone();
        let settings = self.settings.clone();
        let tls = self.tls.clone();
        let watches = self.watches.clone();
        tokio::spawn(async move {
            let prepare = async {
                let local = lane.acquire_owned().await.expect("lane is never closed");
                let global = slots.acquire_owned().await.expect("scheduler is never closed");
                let memory = crate::control::memory().acquire_many(8).await.expect("permanent buffer budget");
                watch.stage(crate::control::Phase::Preflight);
                let result = tokio::task::spawn_blocking(move || {
                    match urls {
                        Some(u) if !u.is_empty() => sender::outgoing_urls(&u).map(|v| (Some(v), Vec::new())),
                        _ => sender::outgoing(&paths).map(|f| (None, f)),
                    }
                }).await.unwrap_or_else(|e| Err(("unreadable", e.to_string())));
                result.map(|(urls, files)| (local, global, memory, urls, files))
            };
            let ready = tokio::select! {
                biased;
                _ = watch.abort.notified() => Err(("cancelled", String::new())),
                result = prepare => result,
            };
            let (_local, _global, _memory, valid_urls, files) = match ready {
                Ok(job) => job,
                Err((why, detail)) => {
                    if why == "cancelled" { watch.state("cancelled", None, None, None); }
                    else { watch.state("failed", None, Some(why), Some(&detail)); }
                    watches.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                    return;
                }
            };
            watch.total.store(sender::payload_bytes(&files), Ordering::Release);
            let current = {
                let l = looking.lock().await;
                let mut g = l.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.transfers.insert(key.clone(), Arc::downgrade(&watch));
                g.endpoint(&watch.receiver).unwrap_or(peer)
            };
            run_send(watch, peer_key, current, files, valid_urls, file_icon, scope, looking, settings, tls, watches).await;
        });
    }

    pub fn cancel(&self, key: &str) {
        if let Some(w) = self.watches.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned() {
            w.cancel();
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_send(
    watch: Arc<SendWatch>,
    peer_key: String,
    mut target: (Ipv6Addr, u16),
    files: Vec<OutgoingFile>,
    urls: Option<Vec<String>>,
    file_icon: Option<Vec<u8>>,
    scope: u32,
    looking: Arc<tokio::sync::Mutex<Looking>>,
    settings: Settings,
    tls: Arc<ClientConfig>,
    watches: Arc<Mutex<HashMap<String, Arc<SendWatch>>>>,
) {
    looking.lock().await.keep_alive(&peer_key, Duration::from_secs(15));
    let mut sent_ok = false;

    let sender_name = settings.lock().unwrap_or_else(|e| e.into_inner()).name.clone();
    let mut retry_deadline = Instant::now() + PRE_ASK_RETRY_WINDOW;
    let mut ask_drops = 0u32;
    let mut refused_retries = 0u32;
    let mut followed_once = false;
    let hard_deadline = Instant::now() + ROTATION_SEND_DEADLINE;
    let mut rotation_retries = 0u32;

    loop {
        let gen_before = looking.lock().await.addr_gen();
        let res = if let Some(u) = &urls {
            sender::deliver_urls(target.0, target.1, scope, tls.clone(), &sender_name, u, &watch).await
        } else {
            sender::deliver(target.0, target.1, scope, tls.clone(), &sender_name, &files, file_icon.as_deref(), &watch)
                .await
        };

        // The local address rotated during connect or /Ask (#440): the receiver
        // is most likely still there, so wait for the new address and retry.
        let rotated = match &res {
            Err(DeliverError::Retryable { detail, .. }) => {
                is_rotation_error(detail) || looking.lock().await.addr_gen() != gen_before
            }
            Err(DeliverError::Timeout { was_accepted: false }) => looking.lock().await.addr_gen() != gen_before,
            _ => false,
        };
        if rotated
            && !watch.was_accepted.load(Ordering::Acquire)
            && !watch.cancelled.load(Ordering::Acquire)
            && rotation_retries < 3
            && Instant::now() < hard_deadline
        {
            rotation_retries += 1;
            let pulsed = {
                let l = looking.lock().await;
                let pulsed = l.repulse_beacon("send_rotated");
                l.keep_alive(&peer_key, Duration::from_secs(15));
                pulsed
            };
            log::info!("local AWDL address rotated during connect; retrying ({rotation_retries}/3, pulsed={pulsed})");
            watch.connecting();
            wait_or_cancel(&watch, if pulsed { REPULSE_PROBE_WAIT } else { ROTATION_RETRY }).await;
            if watch.cancelled.load(Ordering::Acquire) {
                watch.state("cancelled", None, None, None);
                break;
            }
            if let Some(fresh) = looking.lock().await.peer(&watch.receiver) {
                target = fresh;
            }
            continue;
        }

        match res {
            Ok(outcome) => {
                let done = (outcome == Outcome::Sent).then_some(watch.total());
                watch.state(outcome.as_str(), done, None, None);
                sent_ok = outcome == Outcome::Sent;
                break;
            }
            Err(DeliverError::UnconfirmedResponse(status)) => {
                watch.unconfirmed_response(status);
                break;
            }
            Err(DeliverError::Unconfirmed(detail)) => {
                watch.state("failed", Some(watch.total()), Some("unconfirmed"), Some(&detail));
                break;
            }
            Err(DeliverError::ReceiverChanged) => {
                looking.lock().await.invalidate_certificate(&peer_key, &watch.receiver);
                watch.state("failed", None, Some("receiver_changed"), None);
                break;
            }
            Err(DeliverError::Cancelled) => {
                watch.state("cancelled", None, None, None);
                break;
            }
            Err(DeliverError::Retryable {
                ask_drop,
                refused,
                reached,
                detail,
            }) => {
                if watch.cancelled.load(Ordering::Acquire) {
                    watch.state("cancelled", None, None, None);
                    break;
                }
                if ask_drop && !watch.was_accepted.load(Ordering::Acquire) && ask_drops < 3 && Instant::now() < retry_deadline {
                    ask_drops += 1;
                    let pulsed = {
                        let l = looking.lock().await;
                        let pulsed = l.repulse_beacon("send_refused");
                        l.keep_alive(&peer_key, Duration::from_secs(if pulsed { 10 } else { 6 }));
                        pulsed
                    };
                    let now = Instant::now();
                    retry_deadline = extend_retry_deadline(retry_deadline, now, pulsed, hard_deadline);
                    let wait = pre_ask_retry_wait(pulsed);
                    log::info!(
                        "receiver closed connection before /Ask response ({detail}); retrying ({ask_drops}/3, pulsed={pulsed}, wait={} ms)",
                        wait.as_millis()
                    );
                    watch.connecting();
                    wait_or_cancel(&watch, wait).await;
                    if watch.cancelled.load(Ordering::Acquire) {
                        watch.state("cancelled", None, None, None);
                        break;
                    }
                    if let Some(fresh) = looking.lock().await.peer(&watch.receiver) {
                        target = fresh;
                    }
                    continue;
                }
                if refused && !reached && refused_retries < PRE_ASK_MAX_REFUSED_RETRIES && Instant::now() < retry_deadline {
                    refused_retries += 1;
                    let pulsed = {
                        let l = looking.lock().await;
                        let pulsed = l.repulse_beacon("send_refused");
                        l.keep_alive(&peer_key, Duration::from_secs(if pulsed { 10 } else { 6 }));
                        pulsed
                    };
                    let now = Instant::now();
                    retry_deadline = extend_retry_deadline(retry_deadline, now, pulsed, hard_deadline);
                    let wait = pre_ask_retry_wait(pulsed);
                    log::info!(
                        "receiver refused connection ({detail}); retrying ({refused_retries}/{PRE_ASK_MAX_REFUSED_RETRIES}, pulsed={pulsed}, wait={} ms)",
                        wait.as_millis()
                    );
                    wait_or_cancel(&watch, wait).await;
                    if watch.cancelled.load(Ordering::Acquire) {
                        watch.state("cancelled", None, None, None);
                        break;
                    }
                    if let Some(fresh) = looking.lock().await.peer(&watch.receiver) {
                        target = fresh;
                    }
                    continue;
                }
                if !ask_drop && !reached && !followed_once {
                    followed_once = true;
                    let failed_at = Instant::now();
                    let (inner, wanted) = {
                        let l = looking.lock().await;
                        (l.inner.clone(), l.wanted.clone())
                    };
                    let alternate = tokio::select! {
                        _ = watch.abort.notified() => {
                            watch.state("cancelled", None, None, None);
                            break;
                        }
                        r = wait_for_peer(&inner, &wanted, &watch.receiver, target, failed_at, FOLLOW_DURATION) => r,
                    };
                    if let Some(fresh) = alternate {
                        log::info!("receiver came back on port {}; sending again", fresh.1);
                        target = fresh;
                        retry_deadline = (Instant::now() + PRE_ASK_RETRY_WINDOW).min(hard_deadline);
                        ask_drops = 0;
                        refused_retries = 0;
                        continue;
                    }
                }
                let reason = if reached { "broken" } else { "unreachable" };
                watch.state("failed", None, Some(reason), Some(&detail));
                break;
            }
            Err(DeliverError::Timeout { was_accepted }) => {
                if watch.cancelled.load(Ordering::Acquire) {
                    watch.state("cancelled", None, None, None);
                    break;
                }
                if !was_accepted && !watch.reached.load(Ordering::Acquire) && !followed_once {
                    followed_once = true;
                    let failed_at = Instant::now();
                    let (inner, wanted) = {
                        let l = looking.lock().await;
                        (l.inner.clone(), l.wanted.clone())
                    };
                    let alternate = tokio::select! {
                        _ = watch.abort.notified() => {
                            watch.state("cancelled", None, None, None);
                            break;
                        }
                        r = wait_for_peer(&inner, &wanted, &watch.receiver, target, failed_at, FOLLOW_DURATION) => r,
                    };
                    if let Some(fresh) = alternate {
                        log::info!("receiver came back on port {}; sending again", fresh.1);
                        target = fresh;
                        retry_deadline = (Instant::now() + PRE_ASK_RETRY_WINDOW).min(hard_deadline);
                        ask_drops = 0;
                        refused_retries = 0;
                        continue;
                    }
                }
                let reason = if was_accepted { "stalled" } else { "no_answer" };
                watch.state("failed", None, Some(reason), None);
                break;
            }
            Err(DeliverError::Failed { reached, detail }) => {
                if watch.cancelled.load(Ordering::Acquire) {
                    watch.state("cancelled", None, None, None);
                } else {
                    let reason = if reached { "broken" } else { "unreachable" };
                    watch.state("failed", None, Some(reason), Some(&detail));
                }
                break;
            }
        }
    }

    finish_send(&watch.key, &peer_key, sent_ok, &looking, &watches).await;
}

async fn wait_or_cancel(watch: &SendWatch, delay: Duration) {
    tokio::select! {
        _ = tokio::time::sleep(delay) => (),
        _ = watch.abort.notified() => (),
    }
}

async fn wait_for_peer(
    inner: &Arc<Mutex<Inner>>,
    wanted: &Arc<AtomicBool>,
    certificate: &CertificateDer<'_>,
    failed: (Ipv6Addr, u16),
    since: Instant,
    wait: Duration,
) -> Option<(Ipv6Addr, u16)> {
    let deadline = Instant::now() + wait;
    loop {
        {
            let g = inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(endpoint) = g.fresh_endpoint(certificate, failed, since) {
                return Some(endpoint);
            }
        }
        if Instant::now() >= deadline || !wanted.load(Ordering::Acquire) {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn finish_send(
    key: &str,
    peer_key: &str,
    sent_ok: bool,
    looking: &Arc<tokio::sync::Mutex<Looking>>,
    watches: &Arc<Mutex<HashMap<String, Arc<SendWatch>>>>,
) {
    {
        let l = looking.lock().await;
        l.inner.lock().unwrap_or_else(|e| e.into_inner()).transfers.remove(key);
        if sent_ok {
            l.keep_alive(peer_key, POST_SEND_HOLD);
        } else {
            l.release_hold(peer_key);
        }
    }
    watches.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_only_backs_off_for_recent_payload_not_offer_or_post_send_hold() {
        let mut g = Inner::new();
        let now = Instant::now();
        g.hold_until.insert("peer".into(), now + Duration::from_secs(15));
        assert!(!g.uploading(now));
        g.last_upload = Some(now);
        assert!(g.uploading(now + Duration::from_millis(500)));
        assert!(!g.uploading(now + Duration::from_millis(750)));
    }

    #[test]
    fn upload_gate_outlives_progress_but_not_the_owner() {
        let mut g = Inner::new();
        let now = Instant::now();
        let w = SendWatch::new(Events::stdout(), "a".into(), 99, CertificateDer::from(vec![1]), Box::new(|| {}));
        g.transfers.insert("a".into(), Arc::downgrade(&w));
        assert_eq!(g.probe_budget(now, false), 2);
        assert_eq!(g.probe_budget(now, true), 0);
        w.accepted();
        assert_eq!(g.probe_budget(now + Duration::from_secs(12), false), 0);
        drop(w);
        assert!(!g.uploading(now + Duration::from_secs(13)));
    }

    fn peer() -> Peer {
        Peer {
            address: Ipv6Addr::LOCALHOST,
            port: 8770,
            name: None,
            model: None,
            route: sender::Route::default(),
            target_id: format!("airdrop:{}", uuid::Uuid::new_v4()),
            heard: Instant::now(),
            verified_at: None,
            superseded: false,
            certificate: None,
            probing: false,
            next_probe: Instant::now(),
            shy: false,
            fail_count: 0,
        }
    }

    fn identity(byte: u8) -> sender::ReceiverIdentity {
        sender::ReceiverIdentity {
            name: "Phone".into(),
            model: None,
            route: sender::Route::default(),
            certificate: CertificateDer::from(vec![byte]),
        }
    }

    #[test]
    fn port_change_invalidates_a_named_peer_before_reprobe() {
        let mut g = Inner::new();
        let events = Events::stdout();
        g.peers.insert("a".into(), peer());
        g.publish("a", identity(1), &events);
        let old = g.peers["a"].target_id.clone();
        let p = g.peers.get_mut("a").unwrap();
        p.probing = true;
        let (lost_named, cert) = p.refresh(p.address, 8999, Instant::now());
        assert!(lost_named);
        assert!(!p.probing && p.name.is_none() && p.certificate.is_none());
        g.record_lost_cert(cert);
        assert!(g.lost_certs.contains([1u8].as_slice()));
        assert!(g.selected(&old).is_none() && g.selected("a").is_none());
        g.publish("a", identity(2), &events);
        assert!(g.lost_certs.contains([1u8].as_slice()));
        assert_eq!(g.selected("a").unwrap().certificate.as_ref(), &[2]);
        assert!(g.selected(&old).is_none());
        assert!(g.endpoint(&identity(1).certificate).is_none());
    }

    #[tokio::test]
    async fn rotation_follows_the_certificate_even_when_the_old_address_is_held() {
        let events = Events::stdout();
        let mut g = Inner::new();
        let old = peer();
        let mut new = peer();
        new.address = "fe80::2".parse().unwrap();
        new.heard = old.heard + Duration::from_secs(1);
        g.peers.insert("old".into(), old.clone());
        g.peers.insert("new".into(), new.clone());
        g.publish("old", identity(1), &events);
        let selected = g.selected("old").unwrap();
        g.hold_until.insert("old".into(), new.heard);
        let inner = Arc::new(Mutex::new(g));
        let wanted = Arc::new(AtomicBool::new(true));
        let failed_at = Instant::now();
        let wait = |duration| wait_for_peer(&inner, &wanted, &selected.certificate, selected.endpoint, failed_at, duration);
        assert!(wait(Duration::ZERO).await.is_none());
        inner.lock().unwrap().publish("new", identity(1), &events);
        assert_eq!(wait(Duration::ZERO).await, Some((new.address, new.port)));
        let mut g = inner.lock().unwrap();
        assert!(g.selected(&old.target_id).is_none());
        assert!(g.peers["old"].superseded);
        // A late probe for a cached address cannot displace the fresher one.
        g.peers.insert("late".into(), old);
        g.publish("late", identity(1), &events);
        assert!(g.selected("late").is_none());
        assert!(g.selected("new").is_some());
    }

    #[tokio::test]
    async fn selection_expires_instead_of_following_a_namesake_or_reused_address() {
        let twin = |byte| {
            let mut p = peer();
            p.name = Some("Phone".into());
            p.certificate = Some(CertificateDer::from(vec![byte]));
            p
        };
        let mut g = Inner::new();
        g.peers.insert("a".into(), twin(1));
        g.peers.insert("b".into(), twin(2));
        let handle = g.peers["b"].target_id.clone();
        let chosen = g.selected(&handle).unwrap();
        assert_eq!(chosen.key, "b");
        assert_eq!(chosen.certificate.as_ref(), &[2]);
        g.peers.remove("b");
        assert!(g.selected("b").is_none());
        assert!(g.selected(&handle).is_none());
        let inner = Arc::new(Mutex::new(g));
        let wanted = Arc::new(AtomicBool::new(true));
        assert!(wait_for_peer(&inner, &wanted, &chosen.certificate, chosen.endpoint, Instant::now(), Duration::ZERO).await.is_none());

        let mut g = inner.lock().unwrap();
        g.peers.insert("b".into(), twin(3));
        assert!(g.selected(&handle).is_none());
        assert_ne!(g.selected("b").unwrap().certificate, chosen.certificate);
    }

    #[test]
    fn unreachable_backoff_and_resets() {
        let mut p = peer();
        let secs: Vec<u64> = (0..5).map(|_| probe_pause(&mut p, false, false, false).as_secs()).collect();
        assert_eq!(secs, vec![2, 8, 20, 60, 60]);
        assert_eq!(probe_pause(&mut p, false, false, true), REPULSE_PROBE_WAIT);
        assert_eq!(p.fail_count, 0);
        probe_pause(&mut p, false, false, false);
        assert_eq!(probe_pause(&mut p, false, true, false), UNWILLING_PAUSE);
        assert_eq!(p.fail_count, 0);
        probe_pause(&mut p, false, false, false);
        assert_eq!(probe_pause(&mut p, true, false, false), PROBE_PAUSE);
        assert_eq!(p.fail_count, 0);
    }

    #[tokio::test]
    async fn cancelled_search_cleanup_can_run_twice_without_leaking_wake_state() {
        let inner = Arc::new(Mutex::new(Inner::new()));
        {
            let mut g = inner.lock().unwrap();
            g.expect_answer(Instant::now());
            g.beacon_held = true;
            g.wake_after_loss = true;
            g.lost_certs.insert(vec![1]);
        }
        release_search_beacon(&inner).await;
        release_search_beacon(&inner).await;
        let g = inner.lock().unwrap();
        assert!(!g.beacon_held && !g.wake_after_loss);
        assert!(g.wake_check_at.is_none());
        assert!(g.lost_certs.is_empty());
        assert_eq!(g.wake_retries, 0);
    }

    #[test]
    fn yield_beacon_pauses_during_sustained_transfers_and_resumes_after() {
        let mut g = Inner::new();
        let watch = SendWatch::new(Events::stdout(), "a".into(), 99, CertificateDer::from(vec![1]), Box::new(|| {}));
        g.transfers.insert("a".into(), Arc::downgrade(&watch));
        assert!(!g.want_beacon_held(Instant::now(), None)); // Pending /Ask.
        watch.accepted();
        let tick = Duration::from_millis(1);
        let now = g.transfer_since().unwrap() + BEACON_YIELD_AFTER;
        assert!(!g.want_beacon_held(now - tick, None));
        assert!(g.want_beacon_held(now - tick, Some(BEACON_YIELD_AFTER)));
        assert!(g.want_beacon_held(now, None));
        g.beacon_held = true;
        drop(watch);
        g.hold_until.insert("a".into(), now + POST_SEND_HOLD);
        assert!(g.want_beacon_held(now, Some(Duration::ZERO)));
        assert!(!g.want_beacon_held(now, None));

        g.beacon_held = false;
        let now = now + POST_SEND_HOLD + BEACON_YIELD_AFTER;
        assert!(!g.want_beacon_held(now, Some(BEACON_YIELD_AFTER - tick)));
        assert!(g.want_beacon_held(now + tick, Some(BEACON_YIELD_AFTER)));
        g.beacon_held = true;
        let last = now + Duration::from_secs(10);
        assert!(g.want_beacon_held(last, Some(Duration::ZERO)));
        assert!(g.want_beacon_held(last + BEACON_RESUME_AFTER - tick, None));
        assert!(!g.want_beacon_held(last + BEACON_RESUME_AFTER, None));
    }

    #[test]
    fn board_coex_policy_keeps_ble_beacon_active_during_sustained_transfers() {
        let mut g = Inner::new();
        g.keep_beacon_during_transfer = true;
        let mut beacon = Beacon::offline();
        beacon.on = true;
        g.beacon = Some(Arc::new(beacon));

        // Sustained outbound upload >= BEACON_YIELD_AFTER never pauses the BLE beacon,
        // while keeping external repulses quiet during the transfer window.
        let watch = SendWatch::new(
            Events::stdout(),
            "a".into(),
            99,
            CertificateDer::from(vec![1]),
            Box::new(|| {}),
        );
        g.transfers.insert("a".into(), Arc::downgrade(&watch));
        watch.accepted();
        let tick = Duration::from_millis(1);
        let now = g.transfer_since().unwrap() + BEACON_YIELD_AFTER;
        assert!(!g.want_beacon_held(now - tick, None));
        assert!(!g.beacon_yield_suppressed);
        assert!(!g.want_beacon_held(now, None));
        assert!(g.beacon_yield_suppressed);
        assert!(g.take_external_repulse(now).is_none());

        // Post-send hold clears the suppressed quiet window just like normal resume.
        drop(watch);
        g.hold_until.insert("a".into(), now + POST_SEND_HOLD);
        assert!(!g.want_beacon_held(now, None));
        assert!(!g.beacon_yield_suppressed);

        // Sustained inbound receive also keeps BLE active and honors BEACON_RESUME_AFTER quiet window.
        let recv_t = now + POST_SEND_HOLD + BEACON_YIELD_AFTER;
        assert!(!g.want_beacon_held(recv_t, Some(BEACON_YIELD_AFTER)));
        assert!(g.beacon_yield_suppressed);
        assert!(g.take_external_repulse(recv_t).is_none());
        let last = recv_t + Duration::from_secs(10);
        assert!(!g.want_beacon_held(last, Some(Duration::ZERO)));
        assert!(g.beacon_yield_suppressed);
        assert!(!g.want_beacon_held(last + BEACON_RESUME_AFTER - tick, None));
        assert!(g.beacon_yield_suppressed);
        assert!(g.take_external_repulse(last + BEACON_RESUME_AFTER - tick).is_none());
        assert!(!g.want_beacon_held(last + BEACON_RESUME_AFTER, None));
        assert!(!g.beacon_yield_suppressed);
        assert!(g.take_external_repulse(last + BEACON_RESUME_AFTER).is_some());

        // If the policy flips on while the beacon is already held, want_beacon_held returns false
        // so yield_beacon resumes it immediately; flipping back off restores default yield.
        g.beacon_held = true;
        assert!(!g.want_beacon_held(last + BEACON_RESUME_AFTER, Some(BEACON_YIELD_AFTER)));
        g.beacon_held = false;
        g.keep_beacon_during_transfer = false;
        assert!(g.want_beacon_held(last + BEACON_RESUME_AFTER, Some(BEACON_YIELD_AFTER)));
        assert!(!g.beacon_yield_suppressed);
    }

    #[test]
    fn pre_nrpa_rotation_waits_for_idle_and_cooldown() {
        let mut g = Inner::new();
        let mut beacon = Beacon::offline();
        beacon.on = true;
        g.beacon = Some(Arc::new(beacon));
        let watch = SendWatch::new(Events::stdout(), "a".into(), 99, CertificateDer::from(vec![1]), Box::new(|| {}));
        g.transfers.insert("a".into(), Arc::downgrade(&watch));
        assert!(g.take_pre_nrpa_repulse(Instant::now(), true).is_none());
        watch.accepted();
        let now = g.transfer_since().unwrap();
        assert!(g.take_pre_nrpa_repulse(now, true).is_none());
        drop(watch);
        g.last_upload = Some(now);
        assert!(g.take_pre_nrpa_repulse(now, true).is_none());
        let idle = now + POST_SEND_HOLD;
        g.hold_until.insert("a".into(), idle);
        let tick = Duration::from_millis(1);
        assert!(g.take_pre_nrpa_repulse(idle - tick, true).is_none());
        g.beacon_held = true;
        assert!(g.take_pre_nrpa_repulse(idle, true).is_none());
        g.beacon_held = false;
        assert!(g.take_pre_nrpa_repulse(idle, false).is_none());
        assert!(g.take_pre_nrpa_repulse(idle, true).is_some());
        let next = idle + BEACON_REPULSE_COOLDOWN;
        assert!(g.take_pre_nrpa_repulse(next - tick, true).is_none());
        assert!(g.take_pre_nrpa_repulse(next, true).is_some());
    }

    #[test]
    fn losing_last_named_peer_preserves_initial_wake_retries() {
        let mut g = Inner::new();
        let now = Instant::now();
        g.last_repulse = Some(now);
        g.expect_answer(now);
        let mut mac = peer();
        mac.name = Some("Mac".into());
        g.peers.insert("mac".into(), mac);
        g.peer_change(now + Duration::from_secs(1), false);
        assert_eq!(g.wake_retries, 2);
        g.peers.remove("mac");
        g.peer_change(now + Duration::from_secs(2), true);
        assert_eq!(g.wake_retries, 2);
        assert!(g.wake_after_loss);
        assert_eq!(g.wake_check_at, Some(now + WAKE_ANSWER_WAIT));
        assert!(g.wake_unanswered(now + WAKE_ANSWER_WAIT));
        assert_eq!(g.wake_retries, 1);
        assert!(g.wake_unanswered(now + WAKE_ANSWER_WAIT * 3));
        assert_eq!(g.wake_retries, 0);
    }

    #[test]
    fn stale_probe_cannot_request_a_repulse() {
        let mut g = Inner::new();
        let p = peer();
        let id = p.target_id.clone();
        let (addr, port) = (p.address, p.port);
        g.peers.insert("a".into(), p);
        assert!(g.probe_is_current(0, "a", &id, addr, port));
        assert!(!g.probe_is_current(1, "a", &id, addr, port));
        assert!(!g.probe_is_current(0, "a", "old", addr, port));
        assert!(!g.probe_is_current(0, "a", &id, Ipv6Addr::UNSPECIFIED, port));
        assert!(!g.probe_is_current(0, "a", &id, addr, port + 1));
        g.peers.get_mut("a").unwrap().superseded = true;
        assert!(!g.probe_is_current(0, "a", &id, addr, port));
        g.peers.clear();
        assert!(!g.probe_is_current(0, "a", &id, addr, port));
    }

    #[test]
    fn only_a_new_beacon_epoch_consumes_recovery() {
        let mut g = Inner::new();
        let mut seen = None;
        let now = Instant::now();
        g.expect_answer(now);
        assert!(!g.observe_epoch(&mut seen, 1, now));
        assert!(g.last_repulse.is_none());
        assert!(g.wake_unanswered(now + WAKE_ANSWER_WAIT));

        let later = now + BEACON_REPULSE_COOLDOWN;
        lose_phone(&mut g, later);
        assert!(!g.observe_epoch(&mut seen, 1, later));
        assert!(g.wake_after_loss);
        assert!(g.observe_epoch(&mut seen, 2, later));
        assert_eq!(g.last_repulse, Some(later));
        assert!(!g.wake_after_loss && g.lost_certs.is_empty());
        assert!(!g.observe_epoch(&mut seen, 2, later + WAKE_ANSWER_WAIT));
        assert_eq!(g.last_repulse, Some(later));
        assert!(!g.wake_unanswered(later + PEER_CHANGE_COOLDOWN));
    }

    fn lose_phone(g: &mut Inner, now: Instant) {
        let retries = g.wake_retries;
        g.peers.insert("a".into(), peer());
        g.publish("a", identity(1), &Events::stdout());
        assert!(g.remove_peer("a"));
        g.peer_change(now, true);
        assert!(g.lost_certs.contains([1u8].as_slice()));
        assert!(g.wake_after_loss);
        assert_eq!(g.wake_retries, retries.max(1));
    }

    #[test]
    fn lost_certs_are_bounded_and_discarded_when_offline() {
        let mut g = Inner::new();
        for byte in 0..=32 {
            g.record_lost_cert(Some(identity(byte).certificate));
        }
        assert_eq!(g.lost_certs.len(), 32);
        assert!(!g.lost_certs.contains([32u8].as_slice()));

        assert_eq!(g.set_beacon(Arc::new(Beacon::offline())), None);
        assert!(g.lost_certs.is_empty());
        g.record_lost_cert(Some(identity(1).certificate));
        assert!(g.lost_certs.is_empty());
    }

    #[test]
    fn external_repulse_or_recovery_clears_stale_wake_after_loss() {
        let events = Events::stdout();
        let now = Instant::now();
        for external in [true, false] {
            let mut g = Inner::new();
            g.peers.insert("b".into(), peer());
            g.publish("b", identity(2), &events);
            lose_phone(&mut g, now);
            if external {
                g.note_external_repulse(now);
                assert_eq!(g.last_repulse, Some(now));
                assert_eq!(g.wake_retries, 0);
                assert!(g.wake_check_at.is_none());
            } else {
                assert!(g.remove_peer("b"));
                g.peer_change(now, true);
                g.peers.insert("new-a".into(), peer());
                g.publish("new-a", identity(1), &events);
                assert_eq!(g.lost_certs, HashSet::from([vec![2u8]]));
                assert!(g.wake_after_loss);
                g.peers.insert("new-b".into(), peer());
                g.publish("new-b", identity(2), &events);
            }
            assert!(g.lost_certs.is_empty());
            assert!(!g.wake_after_loss);
            assert!(!g.wake_unanswered(now + PEER_CHANGE_COOLDOWN));
        }
    }

    #[test]
    fn after_recovery_only_a_still_pending_peer_needs_a_retry() {
        let events = Events::stdout();
        let now = Instant::now();
        let due = now + BEACON_REPULSE_COOLDOWN;
        let recovered = || {
            let mut g = Inner::new();
            lose_phone(&mut g, now);
            g.peers.insert("pending".into(), Peer { heard: now, ..peer() });
            g.peers.insert("new-a".into(), peer());
            g.publish("new-a", identity(1), &events);
            assert!(g.lost_certs.is_empty() && !g.wake_after_loss);
            assert!(g.has_pending_peer());
            g
        };
        assert!(recovered().wake_unanswered(due));

        let mut resolved = recovered();
        resolved.publish("pending", identity(3), &events);
        assert!(!resolved.wake_unanswered(due));

        let mut expired = recovered();
        assert!(!expired.remove_peer("pending"));
        assert!(!expired.has_pending_peer());
        assert!(!expired.wake_unanswered(due));

        let mut duplicate = recovered();
        duplicate.publish("pending", identity(1), &events);
        assert!(duplicate.peers["pending"].superseded);
        assert!(!duplicate.has_pending_peer());
        assert!(!duplicate.wake_unanswered(due));
    }

    #[test]
    fn unrelated_mac_cannot_cancel_phone_recovery() {
        let events = Events::stdout();
        let now = Instant::now();
        for returns in [false, true] {
            let mut g = Inner::new();
            g.peers.insert("b".into(), peer());
            g.publish("b", identity(2), &events);
            lose_phone(&mut g, now);
            let mut mac = identity(3);
            mac.model = Some("MacBookPro18,1".into());
            g.peers.insert("c".into(), peer());
            g.peer_change(now, false);
            g.publish("c", mac, &events);
            assert!(g.wake_after_loss);
            assert!(g.lost_certs.contains([1u8].as_slice()));
            if returns {
                g.peers.insert("new-a".into(), peer());
                g.publish("new-a", identity(1), &events);
                assert!(!g.wake_after_loss);
            }
            assert_eq!(g.wake_unanswered(now + BEACON_REPULSE_COOLDOWN), !returns);
            assert!(g.lost_certs.is_empty());
        }
    }

    #[test]
    fn external_repulse_consumes_last_peer_recovery() {
        let now = Instant::now();
        for pending in [false, true] {
            let mut g = Inner::new();
            g.expect_answer(now);
            lose_phone(&mut g, now);
            if pending {
                g.peers.insert("pending".into(), peer());
                g.peer_change(now, false);
            }
            g.note_external_repulse(now);
            assert!(!g.wake_after_loss && g.lost_certs.is_empty());
            assert_eq!(g.wake_retries, 0);
            assert!(g.wake_check_at.is_none());
            for seconds in [8, 15, 60] {
                assert!(!g.wake_unanswered(now + Duration::from_secs(seconds)));
            }
        }
    }

    #[test]
    fn post_send_hold_defers_loss_recovery() {
        let now = Instant::now();
        let due = now + BEACON_REPULSE_COOLDOWN;
        let mut g = Inner::new();
        lose_phone(&mut g, now);
        g.hold_until.insert("b".into(), due + POST_SEND_HOLD);
        assert!(!g.wake_unanswered(due));
        assert_eq!(g.wake_retries, 1);
        assert!(g.wake_after_loss && !g.lost_certs.is_empty());
        assert!(g.wake_unanswered(due + POST_SEND_HOLD));
        assert_eq!(g.wake_retries, 0);
        assert!(g.lost_certs.is_empty());
    }

    #[test]
    fn last_named_peer_loss_schedules_one_bounded_recovery() {
        let now = Instant::now();
        let first_due = now + BEACON_REPULSE_COOLDOWN;
        let cooldown_due = now + PEER_CHANGE_COOLDOWN;
        let mut empty = Inner::new();
        empty.peer_change(now, false);
        assert!(empty.wake_check_at.is_none());
        assert!(!empty.wake_unanswered(cooldown_due));

        let mut g = Inner::new();
        lose_phone(&mut g, now);
        assert!(!g.wake_unanswered(first_due - Duration::from_millis(1)));
        assert!(g.wake_unanswered(first_due));
        assert_eq!(g.wake_retries, 0);
        assert!(!g.wake_unanswered(first_due + Duration::from_secs(300)));

        // A recent repulse still enforces the full PEER_CHANGE_COOLDOWN.
        let mut g = Inner::new();
        g.last_repulse = Some(now);
        lose_phone(&mut g, now + Duration::from_secs(5));
        assert!(!g.wake_unanswered(cooldown_due - Duration::from_millis(1)));
        assert!(g.wake_unanswered(cooldown_due));
        assert!(!g.wake_unanswered(cooldown_due + Duration::from_secs(300)));
    }

    #[test]
    fn repulse_and_rotation_wake_unnamed_peers() {
        let inner = Arc::new(Mutex::new(Inner::new()));
        let mut unnamed = peer();
        unnamed.fail_count = 3;
        unnamed.next_probe = Instant::now() + Duration::from_secs(60);
        let mut named = unnamed.clone();
        named.name = Some("iPhone".into());
        inner.lock().unwrap_or_else(|e| e.into_inner()).peers.insert("a".into(), unnamed);
        inner.lock().unwrap_or_else(|e| e.into_inner()).peers.insert("b".into(), named);
        forget_failures(&inner);
        assert_eq!(inner.lock().unwrap_or_else(|e| e.into_inner()).peers["a"].fail_count, 0);
        assert_eq!(inner.lock().unwrap_or_else(|e| e.into_inner()).peers["b"].fail_count, 3);
    }

    #[test]
    fn a_newly_resolved_phone_cancels_the_named_only_retry() {
        for (model, retry) in [(Some("iPhone16,1"), false), (None, false), (Some("MacBookPro18,1"), true)] {
            let t = Instant::now();
            let mut i = Inner::new();
            i.expect_answer(t);
            i.peers.insert("new".into(), peer());
            let mut receiver = identity(1);
            receiver.model = model.map(str::to_owned);
            i.publish("new", receiver, &Events::stdout());
            assert!(!i.wake_unanswered(t + WAKE_ANSWER_WAIT));
            assert_eq!(i.wake_unanswered(t + BEACON_REPULSE_COOLDOWN), retry);
        }
    }

    #[test]
    fn a_persistent_mac_does_not_suppress_a_sleeping_phone() {
        let mut i = Inner::new();
        let t = Instant::now();
        let mut mac = peer();
        mac.name = Some("Mac".into());
        i.peers.insert("mac".into(), mac);
        i.expect_answer(t);
        assert!(!i.wake_unanswered(t + WAKE_ANSWER_WAIT));
        assert!(i.wake_unanswered(t + BEACON_REPULSE_COOLDOWN));
        assert!(!i.wake_unanswered(t + Duration::from_secs(40)));

        let later = t + Duration::from_secs(90);
        i.peers.insert("phone".into(), peer());
        i.peer_change(later, false);
        assert!(i.wake_unanswered(later + BEACON_REPULSE_COOLDOWN));
        i.last_repulse = Some(later + BEACON_REPULSE_COOLDOWN);
        i.peers.remove("phone");
        i.peer_change(later + Duration::from_secs(20), true);
        let due = later + BEACON_REPULSE_COOLDOWN + PEER_CHANGE_COOLDOWN;
        assert!(!i.wake_unanswered(due - Duration::from_secs(1)));
        assert!(i.wake_unanswered(due));
        assert!(!i.wake_unanswered(due + Duration::from_secs(300)));

        // Resolving the new address during the grace period cancels the pulse.
        i.peers.insert("phone".into(), peer());
        i.peer_change(due, false);
        i.peers.get_mut("phone").unwrap().name = Some("iPhone".into());
        assert!(!i.wake_unanswered(due + BEACON_REPULSE_COOLDOWN));
    }

    #[test]
    fn unanswered_wake_is_repeated_a_few_times_only() {
        let t0 = Instant::now();
        let due = t0 + WAKE_ANSWER_WAIT;
        let armed = || {
            let mut i = Inner::new();
            i.expect_answer(t0);
            i
        };
        assert!(!Inner::new().wake_unanswered(due));
        // However long the window stays open, the count is fixed.
        let mut i = armed();
        assert!(!i.wake_unanswered(t0));
        let pulses = (0..3600).filter(|&s| i.wake_unanswered(t0 + Duration::from_secs(s))).count();
        assert_eq!(pulses, WAKE_RETRIES as usize);
        // Not while a file comes in or goes out.
        let mut i = armed();
        i.beacon_held = true;
        assert!(!i.wake_unanswered(due));
        let mut i = armed();
        i.hold_until.insert("a".into(), due + Duration::from_secs(5));
        assert!(!i.wake_unanswered(due));
        // Another pulse in between gets its own time to be answered.
        let mut i = armed();
        i.last_repulse = Some(due - Duration::from_secs(1));
        assert!(!i.wake_unanswered(due));
        assert!(i.wake_unanswered(due - Duration::from_secs(1) + WAKE_ANSWER_WAIT));
        // A receiver that answered ends it; one without a name has not answered.
        let mut peer = Peer {
            address: Ipv6Addr::LOCALHOST,
            port: 1,
            name: None,
            model: None,
            route: sender::Route::default(),
            target_id: format!("airdrop:{}", uuid::Uuid::new_v4()),
            heard: Instant::now(),
            verified_at: None,
            superseded: false,
            certificate: None,
            probing: false,
            next_probe: t0,
            shy: false,
            fail_count: 0,
        };
        let mut i = armed();
        i.peers.insert("a".into(), peer.clone());
        assert!(i.wake_unanswered(due));
        peer.name = Some("iPhone".into());
        i.peers.insert("a".into(), peer);
        assert!(!i.wake_unanswered(due + WAKE_ANSWER_WAIT));
        i.peers.clear();
        assert!(!i.wake_unanswered(due + WAKE_ANSWER_WAIT * 4));
    }

    #[test]
    fn reopening_wakes_again_but_not_at_start_or_while_sending() {
        let mut inner = Inner::new();
        let t0 = Instant::now();
        assert!(!inner.may_wake_again(t0));
        inner.began = Some(t0);
        assert!(!inner.may_wake_again(t0 + Duration::from_secs(1)));
        let later = t0 + BEACON_REPULSE_COOLDOWN;
        assert!(inner.may_wake_again(later));
        inner.hold_until.insert("a".into(), later + Duration::from_secs(5));
        assert!(!inner.may_wake_again(later));
        assert!(inner.may_wake_again(later + Duration::from_secs(5)));
    }

    #[test]
    fn receiver_changed_invalidates_matching_cached_certificate_for_reprobe() {
        let mut g = Inner::new();
        let events = Events::stdout();
        g.peers.insert("a".into(), peer());
        g.publish("a", identity(1), &events);
        let stale = identity(1).certificate;
        let other = identity(2).certificate;
        let old_target = g.peers["a"].target_id.clone();

        // Mismatched cert does not evict a peer that already refreshed.
        assert_eq!(g.peers["a"].certificate.as_ref(), Some(&stale));
        assert_ne!(g.peers["a"].certificate.as_ref(), Some(&other));

        let p = g.peers.get_mut("a").unwrap();
        assert!(p.invalidate(Instant::now()));
        assert!(p.name.is_none() && p.certificate.is_none() && !p.probing);
        assert_ne!(p.target_id, old_target);
        assert!(g.selected(&old_target).is_none() && g.selected("a").is_none());
    }

    #[test]
    fn rotation_errors() {
        assert!(is_rotation_error("tcp:8770 The requested address is not valid in its context. (os error 10049)"));
        assert!(is_rotation_error("An established connection was aborted (os error 10053)"));
        assert!(is_rotation_error("Network is unreachable (os error 101)"));
        assert!(!is_rotation_error("connection refused (os error 10061)"));
        assert!(!is_rotation_error("timed out"));
        assert!(!is_rotation_error("os error 1010)"));
    }

    #[test]
    fn pre_ask_retry_waits_past_ble_repulse_and_extends_deadline_within_hard_cap() {
        assert_eq!(pre_ask_retry_wait(true), REPULSE_PROBE_WAIT);
        assert_eq!(pre_ask_retry_wait(false), PRE_ASK_RETRY_WAIT);

        let t0 = Instant::now();
        let initial = t0 + PRE_ASK_RETRY_WINDOW;
        let hard = t0 + ROTATION_SEND_DEADLINE;
        // Without a BLE repulse, deadline stays unchanged.
        assert_eq!(extend_retry_deadline(initial, t0 + Duration::from_secs(10), false, hard), initial);
        // Near expiry, a real BLE repulse extends past REPULSE_PROBE_WAIT + grace.
        let near_end = t0 + Duration::from_secs(10);
        let extended = extend_retry_deadline(initial, near_end, true, hard);
        assert_eq!(extended, near_end + REPULSE_PROBE_WAIT + PRE_ASK_POST_REPULSE_GRACE);
        // Never exceeds hard_deadline.
        let clamped = extend_retry_deadline(initial, hard - Duration::from_secs(1), true, hard);
        assert_eq!(clamped, hard);
    }

    #[tokio::test]
    async fn wait_for_peer_accepts_reverified_same_endpoint_without_self_supersession() {
        let events = Events::stdout();
        let mut g = Inner::new();
        g.peers.insert("same".into(), peer());
        g.publish("same", identity(1), &events);
        let selected = g.selected("same").unwrap();
        let inner = Arc::new(Mutex::new(g));
        let wanted = Arc::new(AtomicBool::new(true));

        let failed_at = Instant::now();
        // Before re-verification, the failed endpoint is not returned.
        assert!(
            wait_for_peer(&inner, &wanted, &selected.certificate, selected.endpoint, failed_at, Duration::ZERO)
                .await
                .is_none()
        );

        // Ensure Instant strictly advances before republishing the same peer key.
        tokio::time::sleep(Duration::from_millis(5)).await;
        {
            let mut g = inner.lock().unwrap();
            g.publish("same", identity(1), &events);
            assert!(!g.peers["same"].superseded, "re-publishing the same key must not supersede itself");
        }
        assert_eq!(
            wait_for_peer(&inner, &wanted, &selected.certificate, selected.endpoint, failed_at, Duration::ZERO).await,
            Some(selected.endpoint)
        );
    }
}
