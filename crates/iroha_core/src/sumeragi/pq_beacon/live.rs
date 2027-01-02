//! Live PQ beacon for the signed Global NPoS profile. Each operator runs one
//! bounded worker. Peers supply availability only. Local State selects the
//! roster and the durable native certificate authorizes row disclosure.
mod participant;
mod retention;
#[cfg(test)]
pub(super) mod tests;
mod wire;
use super::*;
use crate::{
    IrohaNetwork, NetworkMessage,
    state::{State, StateReadOnly, WorldReadOnly},
    sumeragi::{
        finality::{
            NativeFinalityAtHeightV1, NativeFinalityCursorV1,
            pq::archive::{beacon_name, publish_beacon},
        },
        node::NodeHandle,
    },
};
use inbox::Inbox;
use iroha_crypto::KeyPair;
use iroha_data_model::block::consensus::SumeragiRootScope;
use iroha_fs::PrivateDirectory;
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_model_base::peer::PeerId;
use iroha_p2p::peer::message::PeerMessageRetentionGuard;
use participant::Participant;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    num::{NonZeroU16, NonZeroU64},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use wire::*;

/// Maximum canonical transfer packet, including all metadata.
pub const MAX_PACKET_BYTES: usize = 64 * 1024;
type Incoming = (PeerId, Arc<Vec<u8>>, PeerMessageRetentionGuard);
/// Nonblocking network ingress retaining each original transport credit.
pub type Sender = mpsc::Sender<Incoming>;
/// Single-consumer side of the supervised worker.
pub type Receiver = mpsc::Receiver<Incoming>;
/// A full queue drops replaceable messages. The next poll requests the same offset.
pub fn channel() -> (Sender, Receiver) {
    mpsc::channel(256)
}

const LOCK: &str = "operator.lock";

/// Provision an empty ceremony owner once during offline enrollment.
/// A subsequent launch must open all original directories and the lock.
///
/// # Errors
/// Rejects existing custody, unsafe owners or an incomplete publication.
pub fn provision(home: &PrivateDirectory) -> io::Result<()> {
    home.create_child("keys")?;
    home.create_child("deliveries")?;
    let lock = home.create_lock(LOCK)?;
    iroha_fs::sync_file(&lock)?;
    home.sync()?;
    home.require_same_lock(LOCK, &lock)
}

pub(super) struct Custody {
    home: PrivateDirectory,
    lock: std::fs::File,
    keys: PrivateDirectory,
    deliveries: PrivateDirectory,
}

impl Custody {
    fn acquire(home: PrivateDirectory) -> io::Result<Self> {
        let lock = home.open_existing_lock(LOCK)?;
        lock.try_lock().map_err(io::Error::from)?;
        let keys = home.open_child("keys")?;
        let deliveries = home.open_child("deliveries")?;
        let owner = Self {
            home,
            lock,
            keys,
            deliveries,
        };
        owner.original()?;
        Ok(owner)
    }

    fn original(&self) -> io::Result<&PrivateDirectory> {
        self.home.require_same_lock(LOCK, &self.lock)?;
        self.keys.revalidate()?;
        self.deliveries.revalidate()?;
        Ok(&self.home)
    }
}

impl State {
    /// Bind a separate private, node-local custody root after signed profile selection.
    ///
    /// # Errors
    /// Rejects missing, replaced, repeated or overlapping owners.
    pub fn attach_pq_beacon_custody(&self, home: PrivateDirectory) -> io::Result<()> {
        let staging = &self.pq_beacon_staging;
        let inbox = staging.inbox.get().ok_or(io::ErrorKind::NotFound)?;
        if inbox.read_only {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        home.revalidate()?;
        for public in [&inbox.input, &inbox.archive] {
            public.revalidate()?;
            if home.identity()? == public.identity()?
                || home.path().starts_with(public.path())
                || public.path().starts_with(home.path())
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        staging
            .custody
            .set(Box::new(Custody::acquire(home)?))
            .map_err(|_| io::ErrorKind::AlreadyExists.into())
    }
    /// Whether the signed launch configuration installed independent custody.
    pub fn pq_beacon_custody_attached(&self) -> bool {
        self.pq_beacon_staging.custody.get().is_some()
    }
}

fn decode<T>(bytes: &[u8]) -> Option<T>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    let len = bytes.len();
    norito::decode_canonical_with_limits(
        bytes,
        norito::DecodeLimits::new(
            iroha_crypto::ML_DSA_65_SIGNATURE_BYTES,
            len,
            len * 4,
            len * 8 + 64 * 1024,
            16,
        ),
    )
    .ok()
}
fn bad(_: impl std::fmt::Display) -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn archived(inbox: &Inbox, packet: &Packet) -> Option<Packet> {
    let (back, limit) = match packet.kind {
        FREEZE => (2, MAX_FREEZE_BYTES),
        OPENING => (1, MAX_OPENING_BYTES),
        _ => return None,
    };
    let h = packet.boundary.checked_sub(back)?;
    let original = inbox.archive.read_optional(beacon_name(h), limit).ok()??;
    packet.reply(&original)
}

struct Session {
    round: RoundV1,
    me: Option<u8>,
    participant: Option<Participant>,
    deals: BTreeMap<u8, DealV1>,
    proposal: Option<Vec<u8>>,
    published: bool,
    selected: Option<ControlWitness>,
    cached: Option<ProposalV1>,
    checked: BTreeSet<u8>,
    parts: BTreeMap<(u8, u8), Partial>,
    public_pull: Option<PublicPull>,
    last_public_peer: Option<PeerId>,
    producer: Option<ProducerV1>,
    rows: Option<Vec<u8>>,
    // Set once if this custody already retired the round. No retry can open it.
    retired: bool,
    // The freeze fixes every (recipient, dealer) obligation. A partial
    // response only satisfies the entries whose rows were actually checked.
    pending_rows: BTreeMap<u8, BTreeSet<u8>>,
    opening: Option<Vec<u8>>,
}
impl Session {
    fn new(round: RoundV1, key: &KeyPair) -> Self {
        let me = round
            .keys()
            .iter()
            .position(|k| k == key.public_key())
            .map(|i| i as u8);
        Self {
            round,
            me,
            participant: None,
            deals: BTreeMap::new(),
            proposal: None,
            published: false,
            selected: None,
            cached: None,
            checked: BTreeSet::new(),
            parts: BTreeMap::new(),
            public_pull: None,
            last_public_peer: None,
            producer: None,
            rows: None,
            retired: false,
            pending_rows: BTreeMap::new(),
            opening: None,
        }
    }
    fn needs(&self, peer: u8, kind: u8) -> bool {
        if self.me == Some(peer) {
            return false;
        }
        if self.producer.is_some() {
            return self.opening.is_none()
                && (kind == OPENING || (kind == ROWS && self.pending_rows.contains_key(&peer)));
        }
        match kind {
            REG | DELIVERY | RECEIPT => self
                .participant
                .as_ref()
                .is_some_and(|p| p.needs(peer, kind)),
            DEAL => self.proposal.is_none() && !self.deals.contains_key(&peer),
            FREEZE => !self.checked.contains(&peer),
            _ => false,
        }
    }
    fn select(&mut self, control: Option<ControlWitness>) {
        if self.selected != control {
            self.selected = control;
            self.public_pull = None;
            self.parts.retain(|(_, kind), _| *kind != FREEZE);
            self.checked.clear();
        }
    }

    // A validator may hold the only reachable copy of a different
    // leader's locked proposal. Return a checked public frame by marker
    // without replacing the local proposal or touching private custody.
    fn locked(&mut self, inbox: &Inbox, request: &Packet) -> Option<Packet> {
        if request.kind != FREEZE
            || request.total != 0
            || request.slot != *self.round.slot()
            || request.boundary != self.round.boundary()
            || request.body.len() != 48
        {
            return None;
        }
        let control = ControlWitness::try_from_slice(&request.body).ok()?;
        if self.producer.is_some() && self.selected == Some(control) {
            return request.reply(self.proposal.as_ref()?);
        }
        if self.cached.as_ref().is_none_or(|p| p.control() != &control) {
            let name = inbox::pinned_name(request.boundary - 2, &control);
            let bytes = inbox.input.read_optional(name, MAX_FREEZE_BYTES).ok()??;
            self.cached = Some(ProposalV1::check(&self.round, &control, &bytes).ok()?);
        }
        request.reply(self.cached.as_ref()?.evidence())
    }

    fn serve(&self, peer: Option<u8>, packet: &Packet) -> Option<Packet> {
        let bytes = match packet.kind {
            FREEZE => self.proposal.as_ref(),
            ROWS => {
                peer?;
                self.rows.as_ref()
            }
            OPENING => self.opening.as_ref(),
            other => self.participant.as_ref()?.serve(peer?, other),
        }?;
        packet.reply(bytes)
    }

    fn answer(
        &mut self,
        inbox: &Inbox,
        peer: Option<u8>,
        packet: &Packet,
        public_reads: &mut usize,
    ) -> Option<Packet> {
        if packet.kind == FREEZE && !packet.body.is_empty() {
            // Joining observers need the selected public table too. Share
            // the bounded historical lookup allowance across all senders.
            if *public_reads >= 4 {
                return None;
            }
            *public_reads += 1;
            return self.locked(inbox, packet);
        }
        self.serve(peer, packet)
    }

    fn accept_rows(&mut self, seat: u8, proof: OpeningV1) -> Option<()> {
        let producer = self.producer.as_mut()?;
        if &proof.parent != producer.frozen().parent()
            || proof.reveals.is_empty()
            || proof.reveals.len() > self.round.quorum()
            || proof
                .reveals
                .windows(2)
                .any(|pair| pair[0].dealer >= pair[1].dealer)
        {
            return None;
        }
        let missing = self.pending_rows.get_mut(&seat)?;
        for reveal in proof.reveals {
            if reveal.rows.len() != 1 || reveal.rows[0].seat != seat {
                return None;
            }
            for row in reveal.rows {
                producer.accept(reveal.dealer, row).ok()?;
                missing.remove(&reveal.dealer);
            }
        }
        if missing.is_empty() {
            self.pending_rows.remove(&seat);
        }
        Some(())
    }

    fn admit_deal(&mut self, peer: u8, bytes: &[u8]) -> Option<()> {
        let Qualified { deal } = decode(bytes)?;
        if deal.commitment.dealer != peer {
            return None;
        }
        self.round.verify_deal(&deal).ok()?;
        self.deals.insert(peer, deal);
        Some(())
    }

    fn public_request<'a>(
        &mut self,
        peers: impl Iterator<Item = &'a PeerId>,
        now: Instant,
    ) -> Option<(PeerId, Packet)> {
        let kind = if self.producer.is_some() && self.opening.is_none() {
            OPENING
        } else if self.producer.is_none() && self.selected.is_some() {
            FREEZE
        } else {
            self.public_pull = None;
            return None;
        };
        if self
            .public_pull
            .as_ref()
            .is_none_or(|p| !p.active(kind, now))
        {
            let previous = self.last_public_peer.as_ref();
            let peer = peers
                .filter(|id| !self.round.keys().contains(id.public_key()))
                .min_by_key(|id| (previous.is_some_and(|last| *id <= last), *id))?;
            self.last_public_peer = Some(peer.clone());
            self.public_pull = Some(PublicPull::new(peer.clone(), kind, now));
        }
        let pull = self.public_pull.as_ref()?;
        let mut request = Packet::request(&self.round, kind, pull.partial.offset());
        if kind == FREEZE {
            request.body = self.selected?.as_slice().to_vec();
        }
        Some((pull.peer.clone(), request))
    }

    fn receive_public(
        &mut self,
        inbox: &Inbox,
        peer: &PeerId,
        packet: Packet,
        now: Instant,
    ) -> Option<()> {
        if packet.slot != *self.round.slot() || packet.boundary != self.round.boundary() {
            return None;
        }
        let kind = packet.kind;
        let bytes = self.public_pull.as_mut()?.accept(peer, packet, now)?;
        // A bad complete response also yields to the next peer.
        self.public_pull = None;
        match kind {
            FREEZE if self.producer.is_none() && self.selected.is_some() => {
                self.accept_freeze(inbox, bytes)?;
            }
            OPENING if self.opening.is_none() => self.accept_opening(bytes)?,
            _ => return None,
        }
        Some(())
    }

    fn accept_freeze(&mut self, inbox: &Inbox, bytes: Vec<u8>) -> Option<()> {
        let marker = self.round.freeze_marker(&bytes).ok()?;
        let control = ControlWitness::try_from_slice(&marker).ok()?;
        if self.selected.is_some_and(|expected| control != expected) {
            return None;
        }
        inbox
            .retain(self.round.boundary() - 2, &control, &bytes)
            .ok()?;
        if self.proposal.is_none() {
            self.proposal = Some(bytes);
        }
        Some(())
    }

    fn accept_opening(&mut self, bytes: Vec<u8>) -> Option<()> {
        self.producer
            .as_ref()?
            .frozen()
            .verify_opening(&bytes)
            .ok()?;
        self.opening = Some(bytes);
        Some(())
    }

    fn receive(
        &mut self,
        inbox: &Inbox,
        key: &KeyPair,
        peer: u8,
        packet: Packet,
        can_sign: bool,
    ) -> Option<()> {
        if &packet.slot != self.round.slot()
            || packet.boundary != self.round.boundary()
            || packet.total == 0
            || !self.needs(peer, packet.kind)
        {
            return None;
        }
        let kind = packet.kind;
        let bytes = self.parts.entry((peer, kind)).or_default().accept(packet)?;
        match kind {
            REG | DELIVERY | RECEIPT if can_sign => {
                self.participant
                    .as_mut()?
                    .accept(&self.round, key, peer, kind, &bytes)
                    .ok()?;
            }
            DEAL => self.admit_deal(peer, &bytes)?,
            FREEZE => {
                self.accept_freeze(inbox, bytes)?;
                self.checked.insert(peer);
            }
            ROWS => self.accept_rows(peer, decode(&bytes)?)?,
            OPENING => self.accept_opening(bytes)?,
            _ => return None,
        }
        Some(())
    }

    fn prepare(&mut self, inbox: &Inbox) -> io::Result<()> {
        if self.published {
            return Ok(());
        }
        let height = self.round.boundary() - 2;
        if self.proposal.is_none() {
            if let Some(bytes) = inbox
                .input
                .read_optional(beacon_name(height), MAX_FREEZE_BYTES)?
            {
                self.round.freeze_marker(&bytes).map_err(bad)?;
                self.proposal = Some(bytes.to_vec());
            } else {
                if let Some(p) = &self.participant
                    && !self.deals.contains_key(&p.seat)
                    && let Some(bytes) = p.qualified.clone()
                {
                    self.admit_deal(p.seat, &bytes)
                        .ok_or(io::ErrorKind::InvalidData)?;
                }
                if self.deals.len() >= self.round.quorum() {
                    let deals = self
                        .deals
                        .values()
                        .take(self.round.quorum())
                        .cloned()
                        .collect();
                    self.proposal = Some(ProposalV1::new(&self.round, deals).map_err(bad)?.wire);
                }
            }
        }
        if let Some(bytes) = &self.proposal {
            let control =
                ControlWitness::try_from_slice(&self.round.freeze_marker(bytes).map_err(bad)?)
                    .map_err(|_| io::ErrorKind::InvalidData)?;
            inbox.retain(height, &control, bytes)?;
            publish_beacon(&inbox.input, height, bytes)?;
            self.published = true;
        }
        Ok(())
    }

    fn authorize(
        &mut self,
        inbox: &Inbox,
        home: &PrivateDirectory,
        key: &KeyPair,
        parent: &VerifiedSumeragiBlock,
        control: &ControlWitness,
    ) -> io::Result<()> {
        let height = self.round.boundary() - 2;
        let bytes = inbox.read(height, Some(control), MAX_FREEZE_BYTES)?;
        let freeze = ProposalV1::check(&self.round, control, &bytes).map_err(bad)?;
        let producer = freeze.commit(parent, &inbox.archive).map_err(bad)?;
        // Revokes all private dealing state. Restart goes straight through the
        // certified parent and opens the original pinned inventory read-only.
        self.participant = None;
        self.published = false;
        self.selected = Some(*control);
        self.proposal = Some(freeze.wire);
        self.parts.clear();
        self.public_pull = None;
        self.deals.clear();
        for deal in producer.frozen().deals() {
            for receipt in &deal.receipts {
                self.pending_rows
                    .entry(receipt.seat)
                    .or_default()
                    .insert(deal.commitment.dealer);
            }
        }
        self.producer = Some(producer);
        self.retry_rows(home, key);
        Ok(())
    }

    // Never block other custodians on a busy key or one unavailable record.
    // Only retry the original read-only inventory, after the QC was checked.
    fn retry_rows(&mut self, home: &PrivateDirectory, key: &KeyPair) {
        let (Some(seat), Some(producer)) = (self.me, self.producer.as_ref()) else {
            return;
        };
        let Some(missing) = self.pending_rows.get(&seat) else {
            return;
        };
        if self.opening.is_some() {
            return;
        }
        let Ok(mut proof) =
            participant::release(home, &self.round, key, seat, producer.frozen(), missing)
        else {
            iroha_logger::debug!(seat, "PQ local recipient custody pending");
            return;
        };
        if proof.reveals.is_empty() {
            return;
        }
        // Continue serving everything already restored even if a different
        // record is locked on a later pass. The merged panel stays ordered.
        if let Some(previous) = &self.rows {
            let Some(previous) = decode::<OpeningV1>(previous) else {
                return;
            };
            proof.reveals.extend(previous.reveals);
            proof.reveals.sort_by_key(|reveal| reveal.dealer);
        }
        if let Ok(bytes) = norito::encode_canonical(&proof)
            && self.accept_rows(seat, proof).is_some()
        {
            self.rows = Some(bytes);
        }
    }
    fn finish(&mut self, inbox: &Inbox) -> io::Result<()> {
        if self.published {
            return Ok(());
        }
        let height = self.round.boundary() - 1;
        if self.opening.is_none() {
            let Some(producer) = &self.producer else {
                return Ok(());
            };
            if let Some(bytes) = inbox
                .input
                .read_optional(beacon_name(height), MAX_OPENING_BYTES)?
            {
                producer.frozen().verify_opening(&bytes).map_err(bad)?;
                self.opening = Some(bytes.to_vec());
            } else if let Some((_, bytes)) = producer.outcome().map_err(bad)? {
                self.opening = Some(bytes);
            }
        }
        if let Some(bytes) = &self.opening {
            publish_beacon(&inbox.input, height, bytes)?;
            self.published = true;
        }
        Ok(())
    }
}

fn post(net: &IrohaNetwork, to: &PeerId, packet: Packet) {
    if let Some(bytes) = packet.encode() {
        net.post(iroha_p2p::Post {
            peer_id: to.clone(),
            priority: iroha_p2p::Priority::Low,
            data: NetworkMessage::PqBeacon(bytes),
        });
    }
}
pub(super) fn drive_applied_round(
    state: &State,
    instance: [u8; 32],
    ready: &dyn Fn() -> bool,
) -> Option<(RoundV1, u64)> {
    let view = state.try_view_once().ok()?;
    let tip = view.native_execution_tip()?;
    if tip.root_scope() != SumeragiRootScope::Global
        || view.block_hashes().last() != Some(&tip.iroha_hash())
    {
        return None;
    }
    let height = tip.height().checked_add(1)?;
    let current = &view.world().consensus_schedule().ready(height).ok()?.epoch;
    let round = RoundV1::new(instance, current).ok()?;
    drop(view);
    // An observer has no signing seat to drive application control at B.
    // Its execution archive still needs the certified B-1 opening, even
    // if the next transaction is waiting for that archive. Reuse the
    // inbox's native certificate, control and applied-generation checks.
    // A missing frame or busy view defers to the next tick.
    if height == round.boundary() && ready() {
        state.drive_pq_inbox(instance, height, None);
    }
    Some((round, height))
}

struct Worker {
    cursor: NativeFinalityCursorV1,
    receipt: Option<NativeFinalityAtHeightV1>,
    active: Option<Session>,
    next_poll: Instant,
}
impl Worker {
    fn new() -> Self {
        Self {
            cursor: NativeFinalityCursorV1::new(SumeragiRootScope::Global),
            receipt: None,
            active: None,
            next_poll: Instant::now(),
        }
    }
    fn authenticate(&mut self, state: &State, height: u64) -> io::Result<()> {
        if self
            .receipt
            .as_ref()
            .is_some_and(|r| r.block().height() == height)
        {
            return Ok(());
        }
        let view = state.try_view_once().map_err(bad)?;
        self.receipt = self
            .cursor
            .advance_to_height(
                &view,
                NonZeroU64::new(height).ok_or(io::ErrorKind::InvalidData)?,
                &view.execution_budget(),
                Instant::now() + Duration::from_secs(10),
                NonZeroU16::new(64).expect("nonzero"),
            )
            .map_err(bad)?;
        Ok(())
    }

    fn tick(
        &mut self,
        state: &State,
        node: &NodeHandle,
        key: &KeyPair,
        net: &IrohaNetwork,
        rx: &mut Receiver,
        ready: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let instance = node.instance();
        let Some((round, height)) = drive_applied_round(state, instance.0, ready) else {
            return Ok(());
        };
        let inbox = state
            .pq_beacon_staging
            .inbox
            .get()
            .ok_or(io::ErrorKind::NotFound)?;
        let home = state
            .pq_beacon_staging
            .custody
            .get()
            .ok_or(io::ErrorKind::NotFound)?
            .original()?;
        let freeze = round.boundary() - 2;
        let can_sign = || {
            height <= freeze
                && ready()
                && node.halted().is_none()
                && node.status().is_some_and(|s| {
                    s.instance == instance
                        && s.height == height
                        && s.applied_height.checked_add(1) == Some(height)
                        && !s.awaiting
                        && !s.unanchored
                        && !s.abstaining
                        && s.halted.is_none()
                        && s.signer.is_some()
                        && s.signer == crate::sumeragi::crypto::core_key(key.public_key()).ok()
                })
        };
        if self
            .active
            .as_ref()
            .is_none_or(|a| a.round.slot() != round.slot())
        {
            // Close the previous session before touching finished records. A failed
            // removal keeps its ledger entry and is repeated at the next round.
            self.active = None;
            if let Err(error) = retention::retire(home, inbox, &round) {
                iroha_logger::warn!(height, %error, "PQ finished round retention incomplete");
            }
            self.active = Some(Session::new(round, key));
            self.receipt = None;
            self.next_poll = Instant::now();
        }
        if height > freeze && self.active.as_ref().is_some_and(|a| a.producer.is_none()) {
            self.authenticate(state, freeze)?;
        }
        let session = self.active.as_mut().ok_or(io::ErrorKind::NotFound)?;
        if session.participant.is_none()
            && !session.retired
            && let Some(seat) = session.me
            && can_sign()
        {
            match Participant::open(home, &session.round, key, seat) {
                Ok(participant) => session.participant = Some(participant),
                Err(error) => {
                    session.retired = matches!(error, ceremony::storage::StorageError::Retired);
                    iroha_logger::warn!(height, seat, %error, "PQ local ceremony unavailable");
                }
            }
        }
        if height <= freeze && session.proposal.is_none() {
            // Load any immutable local proposal before consuming fresh offers.
            session.prepare(inbox)?;
        }
        if height == freeze {
            session.select(inbox.wanted(freeze));
        }
        if session.producer.is_some() && Instant::now() >= self.next_poll && ready() {
            session.retry_rows(home, key);
        }
        if let Some(receipt) = &self.receipt
            && session.producer.is_none()
        {
            let control = &receipt
                .native_block()
                .header()
                .ok_or(io::ErrorKind::InvalidData)?
                .control_witness;
            if ready()
                && session
                    .authorize(inbox, home, key, receipt.block(), control)
                    .is_err()
            {
                // A lagging observer may need a different quorum than the one it
                // assembled. Ask for the decided table and keep the original receipt.
                session.select(Some(*control));
            }
        }
        let mut counts = BTreeMap::<PeerId, u8>::new();
        let mut historical = 0;
        for _ in 0..128 {
            if !ready() {
                return Ok(());
            }
            let Ok((peer, bytes, _credit)) = rx.try_recv() else {
                break;
            };
            let count = counts.entry(peer.clone()).or_default();
            if *count >= 12 {
                continue;
            }
            *count += 1;
            let Some(packet) = Packet::decode(&bytes) else {
                continue;
            };
            if packet.boundary != session.round.boundary() || &packet.slot != session.round.slot() {
                // Serve only fixed, public, locally committed evidence during catch-up.
                // A caller can neither name a file nor select an encryption key.
                if packet.total == 0
                    && packet.boundary < height
                    && historical < 4
                    && matches!(packet.kind, FREEZE | OPENING)
                {
                    historical += 1;
                    if let Some(response) = archived(inbox, &packet) {
                        post(net, &peer, response);
                    }
                }
                continue;
            }
            let seat = session
                .round
                .keys()
                .iter()
                .position(|k| k == peer.public_key())
                .map(|i| i as u8);
            if packet.total == 0 {
                if let Some(response) = session.answer(inbox, seat, &packet, &mut historical) {
                    post(net, &peer, response);
                }
            } else if let Some(seat) = seat {
                let _ = session.receive(inbox, key, seat, packet, can_sign());
            } else {
                let _ = session.receive_public(inbox, &peer, packet, Instant::now());
            }
        }

        if !ready() {
            return Ok(());
        }
        if height <= freeze {
            session.prepare(inbox)?;
        } else if session.producer.is_some() {
            session.finish(inbox)?;
        }
        if Instant::now() >= self.next_poll {
            let now = Instant::now();
            session.parts.retain(|_, partial| {
                partial.expire(now);
                partial.offset() != 0
            });
            self.next_poll = now + Duration::from_millis(250);
            // After a complete rotation every old signer may be offline.
            // Only solicit a specific locked freeze or a certified parent's opening.
            if height >= freeze
                && let Some((peer, packet)) = net.online_peers(|peers| {
                    session.public_request(peers.iter().map(|peer| peer.id()), now)
                })
            {
                post(net, &peer, packet);
            }
            for (idx, k) in session.round.keys().iter().enumerate() {
                let seat = idx as u8;
                let peer = PeerId::new(k.clone());
                for kind in [REG, DELIVERY, RECEIPT, DEAL, FREEZE, ROWS, OPENING] {
                    if session.needs(seat, kind) && (height <= freeze || kind >= FREEZE) {
                        let offset = session.parts.get(&(seat, kind)).map_or(0, Partial::offset);
                        let mut request = Packet::request(&session.round, kind, offset);
                        if kind == FREEZE
                            && let Some(control) = session.selected
                        {
                            request.body = control.as_slice().to_vec();
                        }
                        post(net, &peer, request);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Warn only on sustained worker errors. The elapsed-time path also covers
/// a frozen tip. Retain the cooldown across recoveries and round boundaries.
#[derive(Default)]
struct InputWait {
    first: Option<(Instant, usize)>,
    last_warning: Option<Instant>,
}

impl InputWait {
    fn failed(&mut self, now: Instant, height: usize) -> Option<Duration> {
        let (start, first_height) = *self.first.get_or_insert((now, height));
        let elapsed = now.saturating_duration_since(start);
        if (height.saturating_sub(first_height) < 3 && elapsed < Duration::from_secs(15))
            || self.last_warning.is_some_and(|previous| {
                now.saturating_duration_since(previous) < Duration::from_secs(60)
            })
        {
            return None;
        }
        self.last_warning = Some(now);
        Some(elapsed)
    }

    fn recovered(&mut self) {
        self.first = None;
    }
}

/// Start one supervised owner after successful native recovery. A subsequent
/// halt or shutdown revokes both the producer and the transport.
pub fn start(
    state: Arc<State>,
    node: NodeHandle,
    key: KeyPair,
    network: IrohaNetwork,
    mut rx: Receiver,
    shutdown: ShutdownSignal,
) -> Child {
    Child::new(
        tokio::spawn(async move {
            let mut recovery = node.startup_recovery();
            if !recovery.wait_for_success(&shutdown).await {
                return;
            }
            let mut worker = Worker::new();
            let mut wait = InputWait::default();
            loop {
                tokio::select! {
                biased;
                ()=recovery.failed()=>break,
                ()=shutdown.receive()=>break,
                ()=tokio::time::sleep(Duration::from_millis(75))=>{}
                }
                let ready =
                    || recovery.is_ready() && !shutdown.is_sent() && node.halted().is_none();
                if !ready() {
                    break;
                }
                if let Err(error) = tokio::task::block_in_place(|| {
                    worker.tick(&state, &node, &key, &network, &mut rx, &ready)
                }) {
                    let height = state.committed_height();
                    if let Some(elapsed) = wait.failed(Instant::now(), height) {
                        iroha_logger::warn!(
                            height, waiting_seconds = elapsed.as_secs(), kind = ?error.kind(),
                            "PQ beacon still waiting for authenticated input"
                        );
                    } else {
                        iroha_logger::debug!(kind=?error.kind(),"PQ beacon waiting for authenticated input");
                    }
                } else {
                    wait.recovered();
                }
            }
        }),
        OnShutdown::Wait(Duration::from_secs(30)),
    )
}
