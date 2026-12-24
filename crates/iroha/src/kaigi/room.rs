//! One member's side of a call: who can be reached, who speaks, and who holds which key.
//!
//! [`KaigiRoom`] runs the handshakes of [`KaigiMediaOffer`] and the streams of
//! [`group`](super::group) for a whole call. It does no input or output. Feed it what the
//! transport reports, take what it wants sent from [`KaigiRoom::next_outgoing`], and give every
//! call the current [`KaigiMediaView`]. The transport names its sessions by numeric labels, as a
//! Kaigi hub does.
//!
//! | The transport reports | Call |
//! | --- | --- |
//! | connected or reconnected | [`KaigiRoom::joined`] |
//! | nothing, but there is a view again after a gap | [`KaigiRoom::resumed`] |
//! | another session came or went | [`KaigiRoom::peer_joined`], [`KaigiRoom::peer_left`] |
//! | a payload | [`KaigiRoom::receive`] |
//!
//! Call [`KaigiRoom::update`] after every certified read of the roster, at least every few seconds.
//! It renews keys and repeats what got lost.
//!
//! # Who has to know whom
//!
//! A member names itself to others by a signed claim to its seat. Only speakers ask for claims:
//! all of them when they start, and one from every session that comes later. A listener answers a
//! speaker and nobody else, so a call costs two claims for each pair of a speaker and a listener,
//! and none for the many pairs of listeners.
//!
//! # What the transport learns
//!
//! It sees opaque seat tags, media public keys, sizes and times, and no account. Somebody who can
//! also read the call's roster on the ledger can match a media key to its seat. It cannot open
//! media or speak for a member. It can drop, delay and reorder payloads.
//!
//! # What a member can do
//!
//! A member signs the claim to its seat for one transport label, so nobody can take another's
//! place. A member who answers no offer, or whose application is behind, misses media and stops
//! nobody else.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::Duration,
};

use iroha_data_model::soranet::kaigi_route::KAIGI_ROUTE_MAX_SESSIONS_V1;
// The runtime's clock, which tests can pause.
use tokio::time::Instant;

use super::{
    group::{KaigiGroupDelivery, KaigiGroupPublisher, KaigiGroupReceiver},
    *,
};

/// Offers made in one step, so that a large room does not hold the application up. Every member can
/// have one without an answer. A shared limit would let silent members use up the others' turns.
const OFFERS_PER_STEP: usize = 256;
/// Sessions on one transport channel: every seat twice, while members reconnect.
const MAX_LABELS: usize = KAIGI_ROUTE_MAX_SESSIONS_V1 as usize;
/// Claims to a seat that this member's roster does not show yet.
const MAX_EARLY: usize = 256;
/// Largest handshake or key message. Media frames have their own limit.
const MAX_CONTROL_BYTES: usize = 16 * 1024;
/// How long an offer waits for its answer.
const ANSWER_TIME: Duration = Duration::from_secs(10);
/// Least time between two offers to one member, whatever that member sends.
const RETRY_TIME: Duration = Duration::from_secs(15);
/// Links are renewed from this age on, a few at a time and well before they end.
const RENEW_AGE: Duration = Duration::from_secs(150);
/// How long a session's messages are of no use before this member asks it for what is missing.
/// Also the least time between two answers to one member's question.
const ASK_TIME: Duration = Duration::from_secs(2);

/// What a claim asks of the member that gets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::RoomWantV1")]
enum Want {
    Nothing,
    /// The receiver's own claim.
    Claim,
    /// A new handshake with the receiver, whose key the sender cannot use.
    Key,
    /// Both. The sender neither knows the receiver nor can use what it sends.
    Both,
}

impl Want {
    const fn claim(self) -> bool {
        matches!(self, Self::Claim | Self::Both)
    }

    const fn key(self) -> bool {
        matches!(self, Self::Key | Self::Both)
    }
}

#[derive(Clone, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::RoomHelloV1")]
struct Hello {
    /// Names one seat of one call without naming its owner.
    seat: Digest,
    want: Want,
    seal: Seal,
}

impl Hello {
    fn message(seat: &Digest, label: u32, want: Want) -> Result<Digest> {
        commit(b"room-hello", &[seat, &label.to_le_bytes(), &[want as u8]])
    }
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::RoomMessageV1")]
enum Message {
    /// The session with the sender's label holds a seat.
    Hello(Hello),
    /// A speaker's half of a handshake.
    Offer(Vec<u8>),
    /// The listener's half, and the digest of the offer it answers.
    Answer(Digest, Vec<u8>),
    /// A wrapped group key.
    Key(Vec<u8>),
    /// A frame for everybody.
    Frame(Vec<u8>),
}

fn offer_id(wire: &[u8]) -> Result<Digest> {
    commit(b"room-offer", &[wire])
}

/// Something the transport must send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KaigiOutgoing {
    /// Label of the receiving session, or nothing for all of them.
    pub to: Option<u32>,
    /// Whether the payload is media, which may be dropped. Everything else must arrive in order.
    pub media: bool,
    /// Bytes for [`KaigiRoom::receive`] at the other end.
    pub payload: Vec<u8>,
}

/// One authenticated frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KaigiHeard {
    /// Owner of the speaker's seat.
    pub speaker: AccountId,
    /// What the speaker sealed.
    pub media: Vec<u8>,
}

/// The session through which a member can be reached.
#[derive(Clone)]
struct Peer {
    label: u32,
    /// The seat the member has proven.
    seat: Digest,
    /// The member cannot use the key it has, so its link is not good enough.
    asks: bool,
    retry_at: Instant,
    /// When the next question for this member's claim gets an answer.
    answer_at: Instant,
}

struct Pending {
    id: Digest,
    offer: KaigiMediaOffer,
    sent: Instant,
}

struct Speaking {
    /// Absent while nobody else has a media key.
    stream: Option<KaigiGroupPublisher>,
    pending: BTreeMap<AccountId, Pending>,
    todo: VecDeque<AccountId>,
    /// The present key for linked members without a session. They get it when they are back.
    unsent: BTreeMap<AccountId, Vec<u8>>,
}

impl Speaking {
    fn new(view: KaigiMediaView<'_>, identity: &KaigiMediaIdentity) -> Result<Self> {
        Ok(Self {
            stream: Self::open(view, identity)?,
            pending: BTreeMap::new(),
            todo: VecDeque::new(),
            unsent: BTreeMap::new(),
        })
    }

    /// Start a stream that nobody can open yet.
    fn open(
        view: KaigiMediaView<'_>,
        identity: &KaigiMediaIdentity,
    ) -> Result<Option<KaigiGroupPublisher>> {
        let everyone: Vec<_> = view.parties().cloned().collect();
        match KaigiGroupPublisher::start(view, identity, Vec::new(), &everyone) {
            Ok((stream, _)) => Ok(Some(stream)),
            Err(KaigiMediaError::Membership) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// What this member holds of one speaker.
#[derive(Default)]
struct Voice {
    receiver: Option<KaigiGroupReceiver>,
    /// Answered, but the group key has not arrived.
    accepted: Option<KaigiMediaSession>,
    /// The latest message made for a roster this member has not read.
    late: Option<Message>,
}

/// The current state of one member's call. See the [module documentation](self).
pub struct KaigiRoom {
    identity: KaigiMediaIdentity,
    label: Option<u32>,
    /// The roster everything below belongs to.
    binding: Option<MediaBinding>,
    /// This member's seat, as it last claimed it.
    claimed: Option<Digest>,
    seats: BTreeMap<Digest, AccountId>,
    /// Sessions present, with the seat each has proven.
    labels: BTreeMap<u32, Option<AccountId>>,
    peers: BTreeMap<AccountId, Peer>,
    early: BTreeMap<u32, (Hello, Option<Vec<u8>>)>,
    /// Sessions whose messages are of no use, and since when.
    deaf: BTreeMap<u32, Instant>,
    speaking: Option<Speaking>,
    voices: BTreeMap<AccountId, Voice>,
    outbox: VecDeque<KaigiOutgoing>,
}

impl KaigiRoom {
    /// Prepare a call for the member with this identity.
    #[must_use]
    pub const fn new(identity: KaigiMediaIdentity) -> Self {
        Self {
            identity,
            label: None,
            binding: None,
            claimed: None,
            seats: BTreeMap::new(),
            labels: BTreeMap::new(),
            peers: BTreeMap::new(),
            early: BTreeMap::new(),
            deaf: BTreeMap::new(),
            speaking: None,
            voices: BTreeMap::new(),
            outbox: VecDeque::new(),
        }
    }

    /// Next payload for the transport. Take all of them after every other call.
    pub fn next_outgoing(&mut self) -> Option<KaigiOutgoing> {
        self.outbox.pop_front()
    }

    /// Members that have proven their seat to this one on a session that is present: everybody it
    /// can reach if it speaks, and otherwise the speakers.
    pub fn present(&self) -> impl Iterator<Item = &AccountId> {
        self.peers.keys()
    }

    /// Members whose stream this member can open. Right after a change of the roster the key for
    /// it can still be on its way.
    pub fn speakers<'a>(&'a self, view: KaigiMediaView<'a>) -> impl Iterator<Item = &'a AccountId> {
        self.voices
            .iter()
            .filter(move |(_, voice)| voice.linked(view))
            .map(|(owner, _)| owner)
    }

    /// Members that can open what this member says.
    ///
    /// # Errors
    /// As [`Self::update`].
    pub fn listeners(&self, view: KaigiMediaView<'_>) -> Result<Vec<AccountId>> {
        view.validate()?;
        let Some(stream) = self.speaking.as_ref().and_then(|s| s.stream.as_ref()) else {
            return Ok(Vec::new());
        };
        let missing = stream.unlinked(view, Duration::MAX)?;
        Ok(view
            .parties()
            .filter(|owner| {
                *owner != self.identity.owner() && missing.binary_search(owner).is_err()
            })
            .cloned()
            .collect())
    }

    /// The transport connected, or connected again. `label` is this member's session, and `peers`
    /// are the others. Keys outlive a connection, so a short interruption costs no handshake.
    ///
    /// # Errors
    /// As [`Self::update`]. Also refuses more sessions than a call can have.
    pub fn joined(&mut self, view: KaigiMediaView<'_>, label: u32, peers: &[u32]) -> Result<()> {
        if peers.len() > MAX_LABELS {
            return Err(KaigiMediaError::Membership);
        }
        self.outbox.clear();
        self.label = Some(label);
        self.claimed = None;
        self.labels = peers.iter().map(|peer| (*peer, None)).collect();
        self.peers.clear();
        self.early.clear();
        self.deaf.clear();
        if let Some(speaking) = &mut self.speaking {
            speaking.pending.clear();
        }
        self.sync(view)?;
        // The old connection may have lost the last key. Everybody gets a new one on return.
        self.replace_key(view)?;
        self.update(view)
    }

    /// There is a view again after a gap in the certified reads, and the connection stayed. `peers`
    /// are the other sessions now.
    ///
    /// The gap ended all of this member's keys, but a claim belongs to a session and still holds.
    /// The others do not know about the gap, so this member asks for what it lacks.
    ///
    /// # Errors
    /// As [`Self::joined`].
    pub fn resumed(&mut self, view: KaigiMediaView<'_>, peers: &[u32]) -> Result<()> {
        if peers.len() > MAX_LABELS {
            return Err(KaigiMediaError::Membership);
        }
        let present: BTreeSet<_> = peers.iter().copied().collect();
        let gone: Vec<_> = self
            .labels
            .keys()
            .filter(|label| !present.contains(label))
            .copied()
            .collect();
        for label in gone {
            self.peer_left(label);
        }
        self.update(view)?;
        let known: Vec<_> = self.labels.keys().copied().collect();
        for label in present {
            if known.binary_search(&label).is_err() {
                self.peer_joined(view, label)?;
            }
        }
        Ok(())
    }

    /// Another session joined the transport channel.
    ///
    /// # Errors
    /// As [`Self::update`]. Also refuses more sessions than a call can have.
    pub fn peer_joined(&mut self, view: KaigiMediaView<'_>, label: u32) -> Result<()> {
        if self.labels.len() >= MAX_LABELS && !self.labels.contains_key(&label) {
            return Err(KaigiMediaError::Membership);
        }
        self.forget(label);
        self.labels.insert(label, None);
        self.sync(view)?;
        if self.speaking.is_some() {
            self.hello(view, Want::Claim, [Some(label)])?;
        }
        Ok(())
    }

    /// A session left the transport channel. Its member may come back under another label.
    pub fn peer_left(&mut self, label: u32) {
        self.forget(label);
        self.labels.remove(&label);
    }

    /// Drop what a session has proven.
    fn forget(&mut self, label: u32) {
        self.early.remove(&label);
        self.deaf.remove(&label);
        if let Some(owner) = self.labels.get_mut(&label).and_then(Option::take) {
            self.peers.remove(&owner);
            if let Some(speaking) = &mut self.speaking {
                speaking.pending.remove(&owner);
            }
        }
    }

    /// Follow the roster and the clock: replace the group key after a change, renew old links,
    /// repeat unanswered offers, and ask for claims and keys that did not arrive.
    ///
    /// # Errors
    /// [`KaigiMediaError::Inactive`] when the call is over, [`KaigiMediaError::Membership`] when
    /// this member has no seat, and [`KaigiMediaError::MediaKey`] when the seat names another key.
    /// Drop the room in the first two cases. The last can also mean that the ledger has not
    /// committed the key yet.
    pub fn update(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        self.sync(view)?;
        self.catch_up(view);
        // A session that still sends something useless afterwards is asked again.
        let (mut unnamed, mut unheard) = (Vec::new(), Vec::new());
        self.deaf.retain(|label, since| {
            let wait = since.elapsed() < ASK_TIME;
            if !wait {
                let named = self.labels.get(label).is_some_and(Option::is_some);
                let asked = if named { &mut unheard } else { &mut unnamed };
                asked.push(Some(*label));
            }
            wait
        });
        self.hello(view, Want::Both, unnamed)?;
        self.hello(view, Want::Key, unheard)?;
        self.plan(view)?;
        self.offer(view)
    }

    /// Start a stream of this member's own. Peers get its key as they answer, so the first frames
    /// can be lost on them. Does nothing while the member speaks already.
    ///
    /// # Errors
    /// As [`Self::update`].
    pub fn start_speaking(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        self.sync(view)?;
        if self.speaking.is_none() {
            self.speaking = Some(Speaking::new(view, &self.identity)?);
            for peer in self.peers.values_mut() {
                peer.retry_at = Instant::now();
            }
            self.hello(view, Want::Claim, [None])?;
            self.plan(view)?;
        }
        self.offer(view)
    }

    /// End this member's own stream and destroy its keys.
    pub fn stop_speaking(&mut self) {
        self.speaking = None;
    }

    /// Seal one frame for everybody. It is lost if nobody can open it.
    ///
    /// # Errors
    /// [`KaigiMediaError::Rekey`] before [`Self::start_speaking`], [`KaigiMediaError::Frame`] for an
    /// empty or oversized frame, and otherwise as [`Self::update`].
    pub fn speak(&mut self, view: KaigiMediaView<'_>, media: &[u8]) -> Result<()> {
        self.sync(view)?;
        if media.is_empty() || media.len() > KAIGI_MEDIA_MAX_BYTES {
            return Err(KaigiMediaError::Frame);
        }
        let speaking = self.speaking.as_mut().ok_or(KaigiMediaError::Rekey)?;
        let Some(stream) = &mut speaking.stream else {
            return Ok(());
        };
        let frame = match stream.seal(view, media) {
            // The time or payload budget of the group key is spent. Links are still good.
            Err(KaigiMediaError::Rekey) => {
                self.replace_key(view)?;
                let stream = self.speaking.as_mut().and_then(|s| s.stream.as_mut());
                stream.ok_or(KaigiMediaError::Rekey)?.seal(view, media)?
            }
            sealed => sealed?,
        };
        self.push(None, true, &Message::Frame(frame))
    }

    /// Process one payload from the session `from`.
    ///
    /// # Errors
    /// An error concerns this payload alone. Anybody on the transport can cause one, so count it
    /// and carry on. [`Self::update`] reports the state of the room itself.
    pub fn receive(
        &mut self,
        view: KaigiMediaView<'_>,
        from: u32,
        payload: &[u8],
    ) -> Result<Option<KaigiHeard>> {
        self.sync(view)?;
        if payload.len() > MAX_WIRE_BYTES || !self.labels.contains_key(&from) {
            return Err(KaigiMediaError::Frame);
        }
        let message: Message = norito::decode_canonical_with_limits(
            payload,
            norito::canonical_decode_limits(payload.len()),
        )
        .map_err(|_| KaigiMediaError::Frame)?;
        if payload.len() > MAX_CONTROL_BYTES && !matches!(message, Message::Frame(_)) {
            return Err(KaigiMediaError::Frame);
        }
        if let Message::Hello(hello) = message {
            return self.greeted(view, from, hello).map(|()| None);
        }
        let Some(owner) = self.labels.get(&from).cloned().flatten() else {
            if let Some(early) = self.early.get_mut(&from) {
                // The speaker is ahead of this member's roster. Keep its offer with its claim.
                if let Message::Offer(wire) = message {
                    early.1 = Some(wire);
                    return Ok(None);
                }
            } else {
                // This member missed the claim.
                self.unusable(from);
            }
            return Err(KaigiMediaError::Membership);
        };
        match message {
            Message::Answer(id, wire) => self.answered(view, &owner, id, &wire).map(|()| None),
            Message::Frame(wire) => self.heard(view, from, owner, &wire).map(Some),
            message => self.addressed(view, &owner, message).map(|()| None),
        }
    }

    fn push(&mut self, to: Option<u32>, media: bool, message: &Message) -> Result<()> {
        let payload = encode(message)?;
        // Without a transport session there is nobody to send to. `joined` starts over.
        if self.label.is_some() {
            self.outbox.push_back(KaigiOutgoing { to, media, payload });
        }
        Ok(())
    }

    /// Note that a session sent something this member cannot use.
    fn unusable(&mut self, from: u32) {
        self.deaf.entry(from).or_insert_with(Instant::now);
    }

    /// Claim this member's seat on its present session, with one signature for all of `to`.
    fn hello(
        &mut self,
        view: KaigiMediaView<'_>,
        want: Want,
        to: impl IntoIterator<Item = Option<u32>>,
    ) -> Result<()> {
        let mut to = to.into_iter().peekable();
        let (Some(label), Some(_)) = (self.label, to.peek()) else {
            return Ok(());
        };
        let seat = view.seat_tag(self.identity.owner())?;
        let seal = self.identity.seal(&Hello::message(&seat, label, want)?)?;
        let hello = Message::Hello(Hello { seat, want, seal });
        to.try_for_each(|to| self.push(to, false, &hello))
    }

    /// Bring everything in line with the roster in `view`.
    fn sync(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        view.local(&self.identity)?;
        if self
            .binding
            .as_ref()
            .is_none_or(|binding| binding.check(view).is_err())
        {
            self.follow(view)?;
        }
        let own = view.seat_tag(self.identity.owner())?;
        if self.label.is_some() && self.claimed != Some(own) {
            if self.speaking.is_none() {
                // Everybody who has the old claim. A new connection has nobody yet.
                let speakers: Vec<_> = self.peers.values().map(|peer| Some(peer.label)).collect();
                self.hello(view, Want::Nothing, speakers)?;
            } else if self.claimed.is_none() {
                self.hello(view, Want::Claim, [None])?;
            } else {
                self.hello(view, Want::Nothing, [None])?;
            }
            self.claimed = Some(own);
        }
        Ok(())
    }

    /// Take over a changed roster, or the first one after a gap in the certified reads.
    fn follow(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        self.seats = view
            .parties()
            .map(|owner| Ok((view.seat_tag(owner)?, owner.clone())))
            .collect::<Result<_>>()?;
        let former = self.binding.replace(MediaBinding::new(view));
        let gone: Vec<_> = self
            .peers
            .values()
            .filter(|peer| !self.seats.contains_key(&peer.seat))
            .map(|peer| peer.label)
            .collect();
        for label in gone {
            self.forget(label);
        }
        self.voices.retain(|owner, _| view.place(owner).is_ok());
        if former.is_some_and(|former| !former.continuity.holds(view)) {
            let peers: Vec<_> = self.peers.keys().cloned().collect();
            for owner in peers {
                self.miss(view, &owner);
            }
        }
        if let Some(speaking) = &mut self.speaking {
            // These offers name the old roster.
            speaking.pending.clear();
            for peer in self.peers.values_mut() {
                peer.retry_at = Instant::now();
            }
        }
        self.replace_key(view)?;
        // Claims and messages that came before the roster they were made for. One that is wrong,
        // or for a roster that is newer still, concerns its sender alone.
        for (label, (hello, offer)) in std::mem::take(&mut self.early) {
            let _ = self.greeted(view, label, hello);
            if let Some(wire) = offer {
                if let Some(Some(owner)) = self.labels.get(&label).cloned() {
                    let _ = self.addressed(view, &owner, Message::Offer(wire));
                } else if let Some(early) = self.early.get_mut(&label) {
                    early.1 = Some(wire);
                }
            }
        }
        self.catch_up(view);
        self.plan(view)?;
        self.offer(view)
    }

    /// Note that the link to a speaker has ended on this side. The speaker cannot know.
    fn miss(&mut self, view: KaigiMediaView<'_>, owner: &AccountId) {
        let ended = self
            .voices
            .get(owner)
            .is_some_and(|voice| voice.receiver.is_some() && !voice.linked(view));
        if let (true, Some(peer)) = (ended, self.peers.get(owner)) {
            self.unusable(peer.label);
        }
    }

    /// Try again what was made for a later view than this member had.
    fn catch_up(&mut self, view: KaigiMediaView<'_>) {
        let late: Vec<_> = self
            .voices
            .iter_mut()
            .filter_map(|(owner, voice)| Some((owner.clone(), voice.late.take()?)))
            .collect();
        for (owner, message) in late {
            let _ = self.addressed(view, &owner, message);
        }
    }

    /// Check a member's claim to its seat, and send that member what it needs and asks for.
    fn greeted(&mut self, view: KaigiMediaView<'_>, label: u32, hello: Hello) -> Result<()> {
        let Some(owner) = self.seats.get(&hello.seat).cloned() else {
            // The member's roster is newer, or older. A later one of ours decides.
            if self.early.len() >= MAX_EARLY && !self.early.contains_key(&label) {
                return Err(KaigiMediaError::Membership);
            }
            self.early.insert(label, (hello, None));
            return Ok(());
        };
        if owner == self.identity.owner {
            return Err(KaigiMediaError::Authentication);
        }
        hello.seal.verify(
            &view.place(&owner)?.key,
            &Hello::message(&hello.seat, label, hello.want)?,
        )?;
        // One session per member and one member per session. The latest claim holds. A claim that
        // is only repeated keeps the open offer, and no claim brings the next offer forward.
        self.early.remove(&label);
        let now = Instant::now();
        let mut peer = self.peers.get(&owner).cloned().unwrap_or(Peer {
            label,
            seat: hello.seat,
            asks: false,
            retry_at: now,
            answer_at: now,
        });
        if peer.label != label {
            self.forget(peer.label);
            peer.label = label;
            peer.answer_at = now;
        }
        if self.labels.get(&label).and_then(Option::as_ref) != Some(&owner) {
            self.forget(label);
        }
        peer.seat = hello.seat;
        // An offer that is on its way serves the member as well as another one would.
        let offered = self.speaking.as_ref();
        let offered = offered.is_some_and(|speaking| speaking.pending.contains_key(&owner));
        peer.asks |= hello.want.key() && !offered;
        let answer = hello.want.claim() && peer.answer_at <= now;
        if answer {
            peer.answer_at = now + ASK_TIME;
        }
        self.labels.insert(label, Some(owner.clone()));
        self.peers.insert(owner.clone(), peer);
        self.miss(view, &owner);
        if answer {
            // A speaker asks. It may take an old link for good that ended with an earlier run of
            // this application.
            let linked = self
                .voices
                .get(&owner)
                .is_some_and(|voice| voice.linked(view));
            let want = if linked { Want::Nothing } else { Want::Key };
            self.hello(view, want, [Some(label)])?;
        }
        if let Some(speaking) = &mut self.speaking {
            let key = speaking.unsent.remove(&owner);
            speaking.todo.push_front(owner);
            if let Some(wire) = key {
                self.push(Some(label), false, &Message::Key(wire))?;
            }
        }
        self.offer(view)
    }

    /// Make a new group key and send it to every linked member.
    fn replace_key(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        let Some(speaking) = &mut self.speaking else {
            return Ok(());
        };
        speaking.unsent.clear();
        let Some(stream) = &mut speaking.stream else {
            speaking.stream = Speaking::open(view, &self.identity)?;
            return Ok(());
        };
        let absent = stream.unlinked(view, Duration::MAX)?;
        let deliveries = match stream.rekey(view, &self.identity, Vec::new(), &absent) {
            Ok(deliveries) => deliveries,
            // The last other member left.
            Err(KaigiMediaError::Membership) => {
                speaking.stream = None;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        for KaigiGroupDelivery { recipient, wire } in deliveries {
            if let Some(peer) = self.peers.get(&recipient) {
                let label = peer.label;
                self.push(Some(label), false, &Message::Key(wire))?;
            } else if let Some(speaking) = &mut self.speaking {
                speaking.unsent.insert(recipient, wire);
            }
        }
        Ok(())
    }

    /// Drop unanswered offers and list the members who need one.
    fn plan(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        let Some(speaking) = &mut self.speaking else {
            return Ok(());
        };
        speaking
            .pending
            .retain(|_, pending| pending.sent.elapsed() < ANSWER_TIME);
        let Some(stream) = &speaking.stream else {
            speaking.todo.clear();
            return Ok(());
        };
        speaking.todo = stream.unlinked(view, RENEW_AGE)?.into();
        let asking = self.peers.iter().filter(|(_, peer)| peer.asks);
        speaking.todo.extend(asking.map(|(owner, _)| owner.clone()));
        Ok(())
    }

    /// Send the next offers. Those that are left go with the next answer or update.
    fn offer(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        let now = Instant::now();
        let mut made = 0;
        while made < OFFERS_PER_STEP {
            let Some(speaking) = &mut self.speaking else {
                return Ok(());
            };
            let Some(stream) = &speaking.stream else {
                return Ok(());
            };
            let Some(owner) = speaking.todo.pop_front() else {
                return Ok(());
            };
            let Some(peer) = self.peers.get_mut(&owner) else {
                continue;
            };
            if peer.retry_at > now
                || speaking.pending.contains_key(&owner)
                || (!peer.asks && stream.linked(view, &owner, RENEW_AGE))
            {
                continue;
            }
            let (offer, wire) = KaigiMediaOffer::start(view, &self.identity, &owner)?;
            peer.asks = false;
            peer.retry_at = now + RETRY_TIME;
            let label = peer.label;
            let pending = Pending {
                id: offer_id(&wire)?,
                offer,
                sent: now,
            };
            speaking.pending.insert(owner, pending);
            self.push(Some(label), false, &Message::Offer(wire))?;
            made += 1;
        }
        Ok(())
    }

    /// Finish a handshake and hand over the group key.
    fn answered(
        &mut self,
        view: KaigiMediaView<'_>,
        owner: &AccountId,
        id: Digest,
        wire: &[u8],
    ) -> Result<()> {
        let speaking = self.speaking.as_mut().ok_or(KaigiMediaError::Rekey)?;
        if speaking
            .pending
            .get(owner)
            .is_none_or(|pending| pending.id != id)
        {
            return Err(KaigiMediaError::Replay);
        }
        let (Some(pending), Some(stream)) =
            (speaking.pending.remove(owner), speaking.stream.as_mut())
        else {
            return Err(KaigiMediaError::Rekey);
        };
        let session = pending.offer.finish(view, wire)?;
        let key = match stream.admit(view, session) {
            Err(KaigiMediaError::Rekey) => {
                // The group key ended in between, and the handshake went with it.
                if let Some(peer) = self.peers.get_mut(owner) {
                    peer.retry_at = Instant::now();
                }
                self.replace_key(view)?;
                self.plan(view)?;
                None
            }
            admitted => Some(admitted?.wire),
        };
        if let (Some(wire), Some(peer)) = (key, self.peers.get(owner)) {
            let label = peer.label;
            self.push(Some(label), false, &Message::Key(wire))?;
        }
        self.offer(view)
    }

    /// Take a speaker's offer or key.
    fn addressed(
        &mut self,
        view: KaigiMediaView<'_>,
        owner: &AccountId,
        message: Message,
    ) -> Result<()> {
        let voice = self.voices.entry(owner.clone()).or_default();
        let result = match &message {
            Message::Offer(wire) => {
                match KaigiMediaSession::accept(view, &self.identity, owner, wire) {
                    Ok((session, answer)) => {
                        voice.accepted = Some(session);
                        let answer = Message::Answer(offer_id(wire)?, answer);
                        let label = self.peers.get(owner).map(|peer| peer.label);
                        return label.map_or(Ok(()), |to| self.push(Some(to), false, &answer));
                    }
                    Err(error) => Err(error),
                }
            }
            Message::Key(wire) => voice.install(view, owner, wire),
            _ => return Err(KaigiMediaError::Frame),
        };
        if matches!(result, Err(KaigiMediaError::Authentication)) {
            voice.late = Some(message);
        } else if let (Ok(()), Some(peer)) = (&result, self.peers.get(owner)) {
            self.deaf.remove(&peer.label);
        }
        result
    }

    fn heard(
        &mut self,
        view: KaigiMediaView<'_>,
        from: u32,
        owner: AccountId,
        wire: &[u8],
    ) -> Result<KaigiHeard> {
        let voice = self.voices.entry(owner.clone()).or_default();
        let opened = match &mut voice.receiver {
            Some(receiver) => receiver.open(view, wire),
            None => Err(KaigiMediaError::Rekey),
        };
        match opened {
            Ok(media) => {
                self.deaf.remove(&from);
                Ok(KaigiHeard {
                    speaker: owner,
                    media,
                })
            }
            Err(error) => {
                if matches!(
                    error,
                    KaigiMediaError::Rekey | KaigiMediaError::Authentication
                ) {
                    self.unusable(from);
                }
                Err(error)
            }
        }
    }
}

impl Voice {
    fn linked(&self, view: KaigiMediaView<'_>) -> bool {
        let receiver = self.receiver.as_ref();
        receiver.is_some_and(|receiver| receiver.linked(view))
    }

    fn install(&mut self, view: KaigiMediaView<'_>, owner: &AccountId, wire: &[u8]) -> Result<()> {
        let fresh = self
            .accepted
            .as_mut()
            .is_some_and(|session| match &mut self.receiver {
                Some(receiver) => receiver.renew(view, session, wire).is_ok(),
                None => KaigiGroupReceiver::accept(view, owner, session, wire)
                    .map(|receiver| self.receiver = Some(receiver))
                    .is_ok(),
            });
        if fresh {
            self.accepted = None;
        } else {
            // The package may be for the link that is in use.
            self.receiver
                .as_mut()
                .ok_or(KaigiMediaError::Authentication)?
                .rekey(view, wire)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
