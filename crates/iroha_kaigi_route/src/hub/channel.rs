//! The live sessions of each channel and the delivery between them.
use super::{
    HubLimits,
    memory::{ChannelMemory, HubMemory},
    outbox::Outbox,
    revocations::{Revocations, StoredRevocationV1},
};
use crate::{random, record};
use bytes::Bytes;
use iroha_crypto::soranet::replay::PersistentReplayLedger;
use iroha_data_model::soranet::{
    Digest32,
    kaigi_route::{
        KaigiHubFrameV1 as Frame, KaigiRouteClassV1 as Class, KaigiRouteCloseV1 as Close,
        KaigiRouteGrantV1, KaigiRouteRecordKindV1 as Kind, KaigiRouteRevocationV1,
        KaigiRouteTicketBodyV1,
    },
};
use parking_lot::{Mutex, RwLock};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use tokio::{
    sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore},
    task::JoinHandle,
};

/// Why the hub refuses or ends a session, with the revocation that explains it to the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Ending {
    pub(super) code: Close,
    pub(super) revocation: Option<Bytes>,
}

impl From<Close> for Ending {
    fn from(code: Close) -> Self {
        Self {
            code,
            revocation: None,
        }
    }
}

struct Member {
    ticket: KaigiRouteTicketBodyV1,
    outbox: Arc<Outbox>,
}

/// The highest revocation of a channel.
struct Latest {
    revocation: KaigiRouteRevocationV1,
    // The encoded message for relays.
    message: Bytes,
}

impl Latest {
    fn new(revocation: KaigiRouteRevocationV1, wire: &[u8]) -> Self {
        Self {
            revocation,
            message: record::message(Kind::Revocation, wire),
        }
    }

    fn admit(&self, ticket: &KaigiRouteTicketBodyV1) -> Result<(), Ending> {
        self.revocation.admit(ticket).map_err(|_| Ending {
            code: Close::Revoked,
            revocation: Some(self.message.clone()),
        })
    }
}

#[derive(Default)]
struct State {
    members: BTreeMap<u32, Member>,
    // Sessions admitted under the grant's limit that have not joined yet.
    arriving: u32,
    // The label given out last.
    label: u32,
    latest: Option<Latest>,
}

impl State {
    fn admit(&self, ticket: &KaigiRouteTicketBodyV1) -> Result<(), Ending> {
        self.latest
            .as_ref()
            .map_or(Ok(()), |latest| latest.admit(ticket))
    }

    fn notify(&self, frame: &Frame, memory: &Arc<ChannelMemory>) {
        // A label alone always fits a frame.
        if let Ok(message) = record::frame(frame) {
            let message = memory.hold(message);
            for member in self.members.values() {
                member.outbox.control(message.clone());
            }
        }
    }
}

/// One granted channel.
pub(super) struct Channel {
    grant: KaigiRouteGrantV1,
    state: RwLock<State>,
    // The sequence that is durable. Its lock orders revocations of this channel.
    stored: AsyncMutex<u64>,
    // When the open window ends of each ticket that counts against the channel's share.
    used: Mutex<Vec<u64>>,
    memory: Arc<ChannelMemory>,
}

impl Channel {
    fn new(grant: KaigiRouteGrantV1, first_label: u32, memory: &Arc<HubMemory>) -> Self {
        Self {
            grant,
            state: RwLock::new(State {
                label: first_label,
                ..State::default()
            }),
            stored: AsyncMutex::new(0),
            used: Mutex::default(),
            memory: ChannelMemory::new(memory),
        }
    }

    /// Counts what waits in this channel's queues.
    pub(super) const fn memory(&self) -> &Arc<ChannelMemory> {
        &self.memory
    }

    /// End the sessions with the longest queues until all queues of the channel hold no more than
    /// `share` together.
    fn shed(&self, share: usize) {
        if self.memory.held() <= share {
            return;
        }
        let state = self.state.read();
        let mut queues: Vec<_> = state
            .members
            .values()
            .map(|member| (member.outbox.held(), &member.outbox))
            .collect();
        queues.sort_unstable_by_key(|(held, _)| Reverse(*held));
        for (held, outbox) in queues {
            // Another sender may be at this as well. An empty queue frees nothing.
            if held == 0 || self.memory.held() <= share {
                return;
            }
            outbox.close(Close::Slow, None);
        }
    }

    /// The grant every session of this channel presents.
    pub(super) const fn grant(&self) -> &KaigiRouteGrantV1 {
        &self.grant
    }

    /// Count one more ticket against this channel's `share` of the hub's ledger, until its open
    /// window ends.
    ///
    /// An issuer can sign any number of tickets. Without a share it could fill the ledger and keep
    /// every other channel out.
    pub(super) fn claim_ticket(
        &self,
        open_before_ms: u64,
        share: usize,
        now_ms: u64,
    ) -> Result<(), Close> {
        let mut used = self.used.lock();
        used.retain(|end| *end > now_ms);
        if used.len() >= share {
            return Err(Close::Busy);
        }
        used.push(open_before_ms);
        Ok(())
    }

    /// Take back the claim for a ticket that the ledger did not record. A relay that repeats a used
    /// ticket would otherwise use up the share.
    pub(super) fn return_ticket(&self, open_before_ms: u64) {
        let mut used = self.used.lock();
        if let Some(index) = used.iter().position(|end| *end == open_before_ms) {
            used.swap_remove(index);
        }
    }

    /// Reserve one of the grant's sessions until the returned seat is dropped.
    pub(super) fn reserve(
        self: Arc<Self>,
        ticket: &KaigiRouteTicketBodyV1,
        permit: OwnedSemaphorePermit,
    ) -> Result<Seat, Ending> {
        {
            let mut state = self.state.write();
            state.admit(ticket)?;
            // The count is bounded by the grant's own u32.
            let taken = state.arriving as usize + state.members.len();
            if taken >= self.grant.body.max_sessions as usize {
                return Err(Close::Busy.into());
            }
            state.arriving += 1;
        }
        Ok(Seat {
            channel: self,
            place: Place::Arriving,
            _permit: permit,
        })
    }

    /// Apply a revocation that a session of this channel passed on.
    ///
    /// Sessions end at once. The store follows, and only then do the other relays learn it. If
    /// the store fails the hub keeps enforcing the revocation in memory, and the caller ends the
    /// issuer's session so that the issuer sends it again.
    pub(super) async fn revoke(
        self: Arc<Self>,
        wire: Vec<u8>,
        store: Arc<Mutex<Revocations>>,
    ) -> Result<(), Ending> {
        let revocation = KaigiRouteRevocationV1::decode_wire(&wire).map_err(|_| Close::Refused)?;
        let sequence = revocation.body.sequence;
        let mut stored = self.stored.lock().await;
        if sequence <= *stored {
            return Ok(());
        }
        revocation
            .verify(&self.grant.body)
            .map_err(|_| Close::Refused)?;
        let (message, revocation) = {
            let mut state = self.state.write();
            let held = state
                .latest
                .as_ref()
                .filter(|latest| sequence <= latest.revocation.body.sequence);
            // A revocation that is enforced but not durable is stored again when its issuer
            // repeats it. The one that came first under a sequence stays.
            if let Some(held) = held {
                (held.message.clone(), held.revocation.clone())
            } else {
                let latest = Latest::new(revocation.clone(), &wire);
                for member in state.members.values() {
                    if let Err(ending) = latest.admit(&member.ticket) {
                        member.outbox.close(ending.code, ending.revocation);
                    }
                }
                let message = latest.message.clone();
                state.latest = Some(latest);
                (message, revocation)
            }
        };
        let sequence = revocation.body.sequence;
        let entry = StoredRevocationV1 {
            grant: self.grant.clone(),
            revocation,
        };
        let written = tokio::task::spawn_blocking(move || store.lock().store(&entry)).await;
        if !matches!(written, Ok(Ok(()))) {
            tracing::error!("a Kaigi revocation could not be stored");
            return Err(Close::Unavailable.into());
        }
        *stored = sequence;
        drop(stored);
        for member in self.state.read().members.values() {
            member.outbox.control(message.clone());
        }
        Ok(())
    }

    fn is_idle(&self) -> bool {
        let state = self.state.read();
        state.arriving == 0 && state.members.is_empty()
    }
}

enum Place {
    Arriving,
    Joined(u32),
    Left,
}

/// One session's place in its channel. Dropping it leaves the channel.
pub(super) struct Seat {
    channel: Arc<Channel>,
    place: Place,
    // Held until the connection has ended, so that the global limit bounds connections too.
    _permit: OwnedSemaphorePermit,
}

impl Seat {
    pub(super) const fn channel(&self) -> &Arc<Channel> {
        &self.channel
    }

    /// Show the session to the channel under a new label.
    ///
    /// `Joined` is the first record in the session's queue, before anything a peer sends it.
    pub(super) fn join(
        &mut self,
        ticket: &KaigiRouteTicketBodyV1,
        outbox: &Arc<Outbox>,
    ) -> Result<(), Ending> {
        let mut state = self.channel.state.write();
        // The issuer may have ended the session while the member proved its key.
        state.admit(ticket)?;
        let label = state
            .label
            .checked_add(1)
            .ok_or_else(|| Ending::from(Close::Busy))?;
        let memory = &self.channel.memory;
        let joined = record::frame(&Frame::Joined {
            label,
            peers: state.members.keys().copied().collect(),
        })
        .map_err(|_| Close::Busy)?;
        state.notify(&Frame::PeerJoined { label }, memory);
        outbox.control(memory.hold(joined));
        if state.members.is_empty() {
            memory.occupied();
        }
        state.label = label;
        state.arriving -= 1;
        state.members.insert(
            label,
            Member {
                ticket: ticket.clone(),
                outbox: Arc::clone(outbox),
            },
        );
        drop(state);
        self.place = Place::Joined(label);
        Ok(())
    }

    /// Continue the session under a verified and consumed renewal ticket.
    pub(super) fn renew(&self, ticket: &KaigiRouteTicketBodyV1) -> Result<(), Ending> {
        let mut state = self.channel.state.write();
        state.admit(ticket)?;
        if let Place::Joined(label) = self.place
            && let Some(member) = state.members.get_mut(&label)
        {
            member.ticket = ticket.clone();
        }
        Ok(())
    }

    /// Deliver one payload to `to`, or to every other session. Receivers share one encoding.
    ///
    /// A payload for a session that has left is dropped: its sender learns that from `PeerLeft`.
    pub(super) fn deliver(&self, class: Class, to: Option<u32>, payload: Vec<u8>) {
        let Place::Joined(from) = self.place else {
            return;
        };
        let Ok(message) = record::frame(&Frame::Deliver {
            class,
            from,
            payload,
        }) else {
            // `Deliver` is no longer than the `Send` it answers.
            return;
        };
        let message = self.channel.memory.hold(message);
        let push = |member: &Member| match class {
            Class::Control => member.outbox.control(message.clone()),
            Class::Media => member.outbox.media(message.clone()),
        };
        let state = self.channel.state.read();
        match to {
            Some(to) if to == from => {}
            Some(to) => {
                if let Some(member) = state.members.get(&to) {
                    push(member);
                }
            }
            None => state
                .members
                .iter()
                .filter(|(label, _)| **label != from)
                .for_each(|(_, member)| push(member)),
        }
    }

    /// Leave the channel and tell the others.
    pub(super) fn leave(&mut self) {
        let mut state = self.channel.state.write();
        match std::mem::replace(&mut self.place, Place::Left) {
            Place::Arriving => state.arriving -= 1,
            Place::Joined(label) => {
                state.members.remove(&label);
                let memory = &self.channel.memory;
                state.notify(&Frame::PeerLeft { label }, memory);
                if state.members.is_empty() {
                    memory.vacated();
                }
            }
            Place::Left => {}
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Every channel whose grant has not expired.
pub(super) struct Channels {
    max_channels: usize,
    seats: Arc<Semaphore>,
    max_seats: usize,
    channels: Mutex<HashMap<Digest32, Arc<Channel>>>,
    revocations: Arc<Mutex<Revocations>>,
    tickets: Arc<Mutex<PersistentReplayLedger>>,
    memory: Arc<HubMemory>,
}

impl Channels {
    pub(super) fn new(
        limits: &HubLimits,
        tickets: Arc<Mutex<PersistentReplayLedger>>,
        revocations: Revocations,
        stored: Vec<StoredRevocationV1>,
    ) -> std::io::Result<Self> {
        let memory = HubMemory::new(limits.queued_bytes);
        let channels = stored
            .into_iter()
            .map(|StoredRevocationV1 { grant, revocation }| {
                let wire = revocation.encode_wire().map_err(std::io::Error::other)?;
                let mut channel = Channel::new(grant, first_label()?, &memory);
                *channel.stored.get_mut() = revocation.body.sequence;
                channel.state.get_mut().latest = Some(Latest::new(revocation, &wire));
                Ok((channel.grant.body.channel_id, Arc::new(channel)))
            })
            .collect::<std::io::Result<_>>()?;
        Ok(Self {
            max_channels: limits.max_channels,
            seats: Arc::new(Semaphore::new(limits.max_sessions)),
            max_seats: limits.max_sessions,
            channels: Mutex::new(channels),
            revocations: Arc::new(Mutex::new(revocations)),
            tickets,
            memory,
        })
    }

    /// Bytes that wait in all queues.
    pub(super) fn queued_bytes(&self) -> usize {
        self.memory.held()
    }

    /// Bring the queues back within the hub's limit L, after something was put into those of
    /// `channel`.
    ///
    /// Above L, `channel` is cut back to its share, L divided by the N channels with sessions. No
    /// other channel is touched, and none that is within its share. With a constant N this alone
    /// keeps the sum below 2 L: the channels that sent nothing since the sum last was within L hold
    /// at most L, and the others at most their shares, which make up L again.
    ///
    /// Shares shrink as channels join, and a channel that sends nothing more keeps what an earlier
    /// share allowed. Above 2 L therefore every channel is cut back to its present share, which
    /// brings the sum down to L. So it is at most 2 L whenever this returns. Only the records that
    /// other threads are queuing at that moment come on top, one for each thread.
    pub(super) fn relieve(&self, channel: &Channel) {
        if !self.memory.exceeds(1) {
            return;
        }
        channel.shed(self.memory.share());
        if self.memory.exceeds(2) {
            let channels: Vec<_> = self.channels.lock().values().cloned().collect();
            for channel in channels {
                channel.shed(self.memory.share());
            }
        }
    }

    pub(super) const fn revocations(&self) -> &Arc<Mutex<Revocations>> {
        &self.revocations
    }

    /// Reserve a seat for a verified ticket under its verified grant.
    pub(super) fn reserve(
        &self,
        grant: &KaigiRouteGrantV1,
        ticket: &KaigiRouteTicketBodyV1,
        now_ms: u64,
    ) -> Result<Seat, Ending> {
        let permit = Arc::clone(&self.seats)
            .try_acquire_owned()
            .map_err(|_| Close::Busy)?;
        let known = self.channels.lock().get(&grant.body.channel_id).cloned();
        let channel = match known {
            Some(channel) if channel.grant.body == grant.body => channel,
            // One channel ID never carries two grants, or their limits and issuers would mix.
            Some(_) => return Err(Close::Refused.into()),
            None => self.create(grant, now_ms)?,
        };
        channel.reserve(ticket, permit)
    }

    fn create(&self, grant: &KaigiRouteGrantV1, now_ms: u64) -> Result<Arc<Channel>, Ending> {
        if self.channels.lock().len() >= self.max_channels {
            drop(self.forget_expired(now_ms));
        }
        let label = first_label().map_err(|_| Close::Unavailable)?;
        let mut channels = self.channels.lock();
        if channels.len() >= self.max_channels {
            return Err(Close::Busy.into());
        }
        let channel = channels
            .entry(grant.body.channel_id)
            .or_insert_with(|| Arc::new(Channel::new(grant.clone(), label, &self.memory)));
        if channel.grant.body != grant.body {
            return Err(Close::Refused.into());
        }
        Ok(Arc::clone(channel))
    }

    /// Drop the state of every channel whose grant has expired. The returned task removes their
    /// stored revocations.
    ///
    /// The ledger of tickets first remembers the time. If the clock was ahead and these grants
    /// still hold, the ledger then refuses the tickets that the forgotten revocations ended.
    pub(super) fn forget_expired(&self, now_ms: u64) -> Option<JoinHandle<()>> {
        let mut expired = Vec::new();
        self.channels.lock().retain(|channel_id, channel| {
            let keep = now_ms < channel.grant.body.expires_at_ms || !channel.is_idle();
            if !keep {
                expired.push(*channel_id);
            }
            keep
        });
        if expired.is_empty() {
            return None;
        }
        let (store, tickets) = (Arc::clone(&self.revocations), Arc::clone(&self.tickets));
        Some(tokio::task::spawn_blocking(move || {
            if let Err(error) = tickets.lock().purge_expired(now_ms) {
                tracing::warn!(%error, "expired Kaigi revocations stay until the next start");
                return;
            }
            for channel_id in expired {
                if let Err(error) = store.lock().remove(&channel_id) {
                    tracing::warn!(%error, "an expired Kaigi revocation could not be removed");
                }
            }
        }))
    }

    /// Channels held and seats taken.
    pub(super) fn count(&self) -> (usize, usize) {
        (
            self.channels.lock().len(),
            self.max_seats - self.seats.available_permits(),
        )
    }
}

// Labels rise from a random start, so that a payload addressed before a hub restart cannot reach
// another member afterwards. The start leaves half of the labels for the channel.
fn first_label() -> std::io::Result<u32> {
    let [a, b, c, d, ..] = random::digest()?;
    Ok(u32::from_be_bytes([a, b, c, d]) >> 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hub::{
            memory::{PLACE_BYTES, RECORD_BYTES},
            outbox::Next,
        },
        tests::{Issuer, NOW, hub_identity, private_directory, public, random_key},
    };
    use futures::FutureExt as _;
    use iroha_crypto::soranet::replay::{
        ReplayInsertStatus, ReplayLedgerError, ReplayLedgerLimits,
    };
    use iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1;
    use std::path::{Path, PathBuf};

    fn store(directory: &Path) -> PathBuf {
        directory.join("revocations")
    }

    fn tickets(directory: &Path, now_ms: u64) -> Result<PersistentReplayLedger, ReplayLedgerError> {
        PersistentReplayLedger::load(
            directory.join("tickets.norito"),
            b"kaigi.channel.tests",
            ReplayLedgerLimits::new(16, KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1)?,
            now_ms,
        )
    }

    fn open(directory: &Path, hub: &[u8; 32], limits: &HubLimits) -> Channels {
        let tickets = Arc::new(Mutex::new(tickets(directory, NOW).expect("ledger")));
        let (revocations, stored) =
            Revocations::open(&store(directory), hub, limits.max_channels, NOW).expect("store");
        Channels::new(limits, tickets, revocations, stored).expect("channels")
    }

    fn channels(directory: &Path, hub: &[u8; 32]) -> Channels {
        let limits = HubLimits {
            max_channels: 2,
            max_sessions: 8,
            ..HubLimits::default()
        };
        open(directory, hub, &limits)
    }

    const QUEUED_BYTES: usize = 1 << 20;

    /// Channels whose queues share one MiB.
    fn small_memory(directory: &Path, hub: &[u8; 32]) -> Channels {
        let limits = HubLimits {
            queued_bytes: QUEUED_BYTES,
            ..HubLimits::default()
        };
        open(directory, hub, &limits)
    }

    fn label(seat: &Seat) -> u32 {
        let Place::Joined(label) = seat.place else {
            panic!("a joined session");
        };
        label
    }

    fn is_closed(outbox: &Outbox) -> bool {
        outbox.closed().now_or_never().is_some()
    }

    fn join(channels: &Channels, issuer: &Issuer, generation: u64) -> (Seat, Arc<Outbox>) {
        let ticket = issuer.ticket(&public(&random_key()), &random_key(), |ticket| {
            ticket.generation = generation;
        });
        let mut seat = channels
            .reserve(&issuer.grant, &ticket.body, NOW)
            .unwrap_or_else(|ending| panic!("{ending:?}"));
        let limits = HubLimits::default();
        let outbox = Arc::new(Outbox::new(
            limits.control_queue,
            limits.media_queue,
            Arc::clone(seat.channel().memory()),
        ));
        seat.join(&ticket.body, &outbox).expect("join");
        (seat, outbox)
    }

    fn waiting(outbox: &Outbox) -> Vec<Next> {
        std::iter::from_fn(|| outbox.next().now_or_never())
            .take_while(|next| !matches!(next, Next::Close(_)))
            .collect()
    }

    #[test]
    fn a_share_of_the_ledger_frees_up_as_open_windows_end() {
        let directory = private_directory();
        let hub = hub_identity();
        let channels = channels(directory.path(), hub.public_key());
        let (seat, _) = join(&channels, &Issuer::new(&hub, 8), 1);
        let channel = seat.channel();
        assert_eq!(channel.claim_ticket(NOW + 10, 2, NOW), Ok(()));
        assert_eq!(channel.claim_ticket(NOW + 20, 2, NOW), Ok(()));
        assert_eq!(channel.claim_ticket(NOW + 30, 2, NOW), Err(Close::Busy));
        channel.return_ticket(NOW + 20);
        assert_eq!(channel.claim_ticket(NOW + 30, 2, NOW), Ok(()));
        assert_eq!(channel.claim_ticket(NOW + 40, 2, NOW + 9), Err(Close::Busy));
        assert_eq!(channel.claim_ticket(NOW + 40, 2, NOW + 10), Ok(()));
        // One that nobody claimed changes nothing.
        channel.return_ticket(NOW + 99);
        assert_eq!(
            channel.claim_ticket(NOW + 50, 2, NOW + 10),
            Err(Close::Busy)
        );
    }

    #[test]
    fn receivers_of_a_broadcast_share_one_encoded_payload() {
        let directory = private_directory();
        let hub = hub_identity();
        let channels = channels(directory.path(), hub.public_key());
        let issuer = Issuer::new(&hub, 8);
        let (sender, own) = join(&channels, &issuer, 1);
        let others = [(); 3].map(|()| join(&channels, &issuer, 1));
        for outbox in others.iter().map(|(_, outbox)| outbox).chain([&own]) {
            waiting(outbox);
        }
        for class in [Class::Control, Class::Media] {
            sender.deliver(class, None, vec![1; 1_000]);
            let received = others.each_ref().map(|(_, outbox)| {
                let [Next::Record(record)] = &waiting(outbox)[..] else {
                    panic!("one payload each");
                };
                record.as_ptr()
            });
            assert!(received.iter().all(|record| *record == received[0]));
        }
        assert!(waiting(&own).is_empty());
        assert_eq!(channels.count(), (1, 4));
    }

    #[test]
    fn a_payload_counts_once_for_all_its_receivers_until_the_last_has_taken_it() {
        let directory = private_directory();
        let hub = hub_identity();
        let channels = channels(directory.path(), hub.public_key());
        let issuer = Issuer::new(&hub, 8);
        let (mut sender, own) = join(&channels, &issuer, 1);
        let others = [(); 3].map(|()| join(&channels, &issuer, 1));
        for outbox in others.iter().map(|(_, outbox)| outbox).chain([&own]) {
            waiting(outbox);
        }
        assert_eq!(channels.queued_bytes(), 0);
        let payload = vec![1; 1_000];
        let record = record::frame(&Frame::Deliver {
            class: Class::Media,
            from: label(&sender),
            payload: payload.clone(),
        });
        let mut held = record.expect("frame").len() + RECORD_BYTES + 3 * PLACE_BYTES;
        sender.deliver(Class::Media, None, payload);
        assert_eq!(channels.queued_bytes(), held);
        assert_eq!(sender.channel().memory().held(), held);
        for (_, outbox) in &others[1..] {
            waiting(outbox);
            held -= PLACE_BYTES;
            assert_eq!(channels.queued_bytes(), held);
        }
        waiting(&others[0].1);
        assert_eq!(channels.queued_bytes(), 0);
        // Whatever still waits goes with its session.
        sender.deliver(Class::Control, None, vec![1; 1_000]);
        sender.leave();
        assert!(channels.queued_bytes() > 0);
        drop((sender, own, others));
        assert_eq!(channels.queued_bytes(), 0);
    }

    #[test]
    fn a_channel_over_its_share_loses_stalled_receivers_and_another_loses_nothing() {
        let directory = private_directory();
        let hub = hub_identity();
        let channels = small_memory(directory.path(), hub.public_key());
        let (greedy, quiet) = (Issuer::new(&hub, 8), Issuer::new(&hub, 8));
        let (speaker, _own) = join(&channels, &quiet, 1);
        let (listener, listening) = join(&channels, &quiet, 1);
        let (sender, _own) = join(&channels, &greedy, 1);
        let stalled = [(); 6].map(|()| join(&channels, &greedy, 1));
        waiting(&listening);

        // Nobody takes anything. Every payload is different and goes to one receiver.
        for number in 0..400_usize {
            let (receiver, _) = &stalled[number % 6];
            let payload = vec![u8::try_from(number % 251).expect("byte"); 10_000];
            sender.deliver(Class::Control, Some(label(receiver)), payload);
            channels.relieve(sender.channel());
            assert!(channels.queued_bytes() <= 2 * QUEUED_BYTES);
            // The other channel goes on, also while the hub is over its limit.
            if number.is_multiple_of(40) {
                speaker.deliver(Class::Media, Some(label(&listener)), vec![2; 1_000]);
                channels.relieve(speaker.channel());
            }
        }
        // No queue reached a limit of its own: each got less than a quarter of its 4 MiB.
        let ended = stalled.iter().filter(|(_, outbox)| is_closed(outbox));
        assert!(ended.count() >= 3);
        for (_, outbox) in &stalled {
            if is_closed(outbox) {
                assert_eq!(outbox.next().now_or_never(), Some(Next::Close(Close::Slow)));
            }
        }
        assert!(!is_closed(&listening));
        assert_eq!(waiting(&listening).len(), 10);
    }

    #[test]
    fn tiny_payloads_count_with_their_places() {
        let directory = private_directory();
        let hub = hub_identity();
        let channels = small_memory(directory.path(), hub.public_key());
        let issuer = Issuer::new(&hub, 8);
        let (sender, _own) = join(&channels, &issuer, 1);
        let (_seat, stalled) = join(&channels, &issuer, 1);
        // The payloads alone would come to 8 KiB, and the queue takes this many records.
        for _ in 0..HubLimits::default().control_queue.records - 1 {
            sender.deliver(Class::Control, None, vec![1]);
            channels.relieve(sender.channel());
            assert!(channels.queued_bytes() <= QUEUED_BYTES);
        }
        assert!(is_closed(&stalled));
    }

    #[test]
    fn the_queues_stay_within_twice_the_limit_while_shares_shrink() {
        let directory = private_directory();
        let hub = hub_identity();
        let channels = small_memory(directory.path(), hub.public_key());
        // Each channel uses up the share it has when it joins: L + L/2 + L/3 + L/4 is above 2 L.
        let mut calls = Vec::new();
        for number in 1..=4 {
            let issuer = Issuer::new(&hub, 8);
            let (sender, _own) = join(&channels, &issuer, 1);
            let (receiver, stalled) = join(&channels, &issuer, 1);
            let memory = Arc::clone(sender.channel().memory());
            while memory.held() + 11_000 <= QUEUED_BYTES / number {
                sender.deliver(Class::Control, Some(label(&receiver)), vec![1; 10_000]);
                channels.relieve(sender.channel());
                assert!(channels.queued_bytes() <= 2 * QUEUED_BYTES);
            }
            calls.push((sender, receiver, stalled));
        }
        assert!(channels.queued_bytes() <= QUEUED_BYTES);
        let ended: Vec<_> = calls
            .iter()
            .map(|(_, _, stalled)| is_closed(stalled))
            .collect();
        assert_eq!(
            ended,
            [true, true, true, false],
            "only those above a quarter"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_revocation_that_cannot_be_stored_is_enforced_and_stored_when_repeated() {
        use std::{fs, os::unix::fs::PermissionsExt as _};
        let directory = private_directory();
        let hub = hub_identity();
        let channels = channels(directory.path(), hub.public_key());
        let issuer = Issuer::new(&hub, 8);
        let (host, other) = (join(&channels, &issuer, 2), join(&channels, &issuer, 2));
        let old = join(&channels, &issuer, 1);
        waiting(&other.1);
        let revocation = issuer.revocation(3, 2, &[]);
        let revoke = async || {
            Arc::clone(host.0.channel())
                .revoke(
                    revocation.encode_wire().expect("wire"),
                    Arc::clone(channels.revocations()),
                )
                .await
        };
        let mode = |mode| {
            let store = store(directory.path());
            fs::set_permissions(store, fs::Permissions::from_mode(mode)).expect("mode");
        };

        mode(0o500);
        let failed = revoke().await;
        mode(0o700);
        assert_eq!(failed, Err(Close::Unavailable.into()));
        assert!(old.1.closed().now_or_never().is_some(), "ended at once");
        assert!(
            waiting(&other.1).is_empty(),
            "not durable, so not forwarded"
        );

        revoke().await.expect("repeated");
        let message = record::message(Kind::Revocation, &revocation.encode_wire().expect("wire"));
        assert_eq!(waiting(&other.1), [Next::Record(message)]);
        revoke().await.expect("known");
        assert!(waiting(&other.1).is_empty());
        let (_, stored) =
            Revocations::open(&store(directory.path()), hub.public_key(), 2, NOW).expect("reopen");
        assert_eq!(stored[0].revocation, revocation);
    }

    #[tokio::test]
    async fn a_channel_is_forgotten_with_its_revocation_once_its_grant_has_expired() {
        let directory = private_directory();
        let hub = hub_identity();
        let channels = channels(directory.path(), hub.public_key());
        let issuer = Issuer::new(&hub, 8);
        let (seat, _) = join(&channels, &issuer, 1);
        Arc::clone(seat.channel())
            .revoke(
                issuer.revocation(1, 0, &[]).encode_wire().expect("wire"),
                Arc::clone(channels.revocations()),
            )
            .await
            .expect("stored");
        let expires_at_ms = issuer.grant.body.expires_at_ms;
        assert!(channels.forget_expired(expires_at_ms - 1).is_none());
        assert!(channels.forget_expired(expires_at_ms).is_none(), "in use");
        drop(seat);
        channels
            .forget_expired(expires_at_ms)
            .expect("expired")
            .await
            .expect("removed");
        assert_eq!(channels.count(), (0, 0));
        let (_, stored) =
            Revocations::open(&store(directory.path()), hub.public_key(), 2, NOW).expect("reopen");
        assert!(stored.is_empty());

        // If the clock was ahead, a ticket that the forgotten revocation ended could still open.
        // The ledger has seen that time, so it takes none until then, also after a restart.
        drop(channels);
        let tickets = tickets(directory.path(), NOW).expect("the same ledger");
        assert_eq!(
            tickets.preflight(&[1; 32], NOW + 60_000, NOW),
            ReplayInsertStatus::Expired
        );
    }
}
