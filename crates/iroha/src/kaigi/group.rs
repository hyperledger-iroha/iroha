//! One encrypted stream per speaker, delivered unchanged to every other member.
//!
//! A speaker opens a pairwise channel to **each** listener with [`KaigiMediaOffer`]. The first
//! [`KaigiGroupPublisher::start`] turns those channels into *links* and returns one wrapped group
//! key per listener. Deliver each package to its recipient, then fan out every sealed frame
//! unchanged. The listener turns its end of the channel into a link with
//! [`KaigiGroupReceiver::accept`].
//!
//! # When members come and go
//!
//! Every change of the roster ends the group key, so somebody who left cannot follow the call and
//! somebody who joined cannot open what was said before. The links between the members who stay
//! are still good. [`KaigiGroupPublisher::rekey`] sends a new group key over them and needs a
//! handshake only with members who are new, changed their media key, or whose link has reached its
//! five minutes. [`KaigiGroupPublisher::unlinked`] names them. A join in a room of a thousand
//! therefore costs a speaker one handshake and a thousand short packages, not a thousand
//! handshakes.
//!
//! # Members who do not answer
//!
//! A member can hold a seat and be offline. It must not keep the others from talking, so a speaker
//! names the members it goes on without. They get no key and cannot follow. When one of them
//! answers later, [`KaigiGroupPublisher::admit`] sends it the present key alone.
//!
//! A link ends with a gap in the certified reads, with any change of one of its two seats (also a
//! departure and return between two reads), and with its age.
//!
//! # What a listener can do
//!
//! The speaker signs frames with a fresh key for each group key. The one-use key of the handshake,
//! which the speaker's media key signed, certifies it to that one listener. A package therefore
//! stays below 512 bytes, also with a post-quantum media key. A listener who holds the group key
//! can decrypt frames, but it cannot sign as the speaker. Use a separate stream for each speaker,
//! and keep one receiver per speaker. Listeners can still copy received content.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use norito::streaming::ContentKeyUpdate;
use rand::rand_core::TryRng as _;

use super::*;

const FIRST: u64 = 1;
const NONCE_BYTES: usize = 12; // X25519ChaCha20Poly1305
const KEY_BYTES: usize = 32;

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::GroupKeyV1")]
struct KeyPacket {
    update: ContentKeyUpdate,
    issued_ms: u64,
    signing_key: PublicKey,
    certificate: Signature,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::GroupFrameV1")]
struct SignedFrame {
    frame: MediaFrame,
    signature: Signature,
}

fn group_id(
    view: KaigiMediaView<'_>,
    publisher: &AccountId,
    signing_key: &PublicKey,
    issued_ms: u64,
    key: &Digest,
) -> Result<Digest> {
    let mut seat = Vec::with_capacity(SEAT_BYTES);
    bind_seat(&mut seat, publisher, Some(view.place(publisher)?));
    commit(
        b"group-stream",
        &[
            &view.roster.digest,
            &seat,
            &encode(signing_key)?,
            &issued_ms.to_le_bytes(),
            blake3::hash(key).as_bytes(),
        ],
    )
}

fn signed_digest(channel: &Digest, frame: &MediaFrame) -> Result<Digest> {
    commit(
        b"group-frame",
        &[channel, &frame.sequence.to_le_bytes(), &frame.ciphertext],
    )
}

/// What stays of a pairwise channel once it carries group keys: one direction, one wrapping key.
struct Link {
    /// The two seats, without the rest of the roster.
    seats: Digest,
    continuity: Continuity,
    channel: Digest,
    suite: EncryptionSuite,
    key: Zeroizing<Digest>,
    certifier: Certifier,
    started: Instant,
    started_ms: u64,
    /// Newest group key this link carried. Each number wraps at most one key.
    generation: u64,
    /// Newest roster epoch and committed time at which it did. An older view cannot use it.
    seen: (u64, u64),
}

impl Link {
    /// Take over an untouched channel. It must never have carried ordinary media, because the
    /// wrapping key would then have two uses.
    fn new(
        view: KaigiMediaView<'_>,
        session: &mut KaigiMediaSession,
        sending: bool,
    ) -> Result<Self> {
        session.epoch.authorize(view)?;
        if session.publishes() != sending {
            return Err(KaigiMediaError::Membership);
        }
        if session.epoch.sent != 0 || session.epoch.received != 0 {
            return Err(KaigiMediaError::Rekey);
        }
        let (publisher, viewer) = if sending {
            (&session.local, &session.peer)
        } else {
            (&session.peer, &session.local)
        };
        let keys = session.epoch.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
        Ok(Self {
            seats: view.seats(publisher, viewer)?,
            continuity: Continuity::new(view),
            channel: session.epoch.channel,
            suite: session.epoch.suite,
            key: Zeroizing::new(keys[usize::from(!sending)]),
            certifier: session.certifier.clone(),
            started: session.epoch.started,
            started_ms: session.epoch.cadence.started_at_ms(),
            generation: 0,
            seen: (view.roster.epoch, view.ledger_ms),
        })
    }

    /// Whether the link still joins the same two seats and is younger than `age` by both clocks.
    fn holds(
        &self,
        view: KaigiMediaView<'_>,
        publisher: &AccountId,
        viewer: &AccountId,
        age: Duration,
    ) -> bool {
        let age = age.min(LINK_MAX_AGE);
        view.ledger_ms
            .checked_sub(self.started_ms)
            .is_some_and(|ms| Duration::from_millis(ms) <= age)
            && self.started.elapsed() <= age
            && view.roster.epoch >= self.seen.0
            && view.ledger_ms >= self.seen.1
            && self.continuity.holds(view)
            && view
                .seats(publisher, viewer)
                .is_ok_and(|seats| seats == self.seats)
    }

    fn nonce(&self, generation: u64) -> Result<Vec<u8>> {
        let seed = commit(b"group-wrap", &[&self.channel, &generation.to_le_bytes()])?;
        crypto::derive_chunk_nonce(&seed, 0, &self.suite)
            .map_err(|_| KaigiMediaError::Authentication)
    }

    /// Wrap a group key under the next generation. The generation is spent even if the caller
    /// then throws the package away.
    fn wrap(&mut self, key: &Digest) -> Result<ContentKeyUpdate> {
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(KaigiMediaError::Rekey)?;
        let gck_wrapped = crypto::wrap_gck(
            &self.suite,
            &self.key,
            &self.nonce(self.generation)?,
            key,
            self.generation,
            FIRST,
        )
        .map_err(|_| KaigiMediaError::Authentication)?;
        Ok(ContentKeyUpdate {
            content_key_id: self.generation,
            valid_from_segment: FIRST,
            gck_wrapped,
        })
    }

    fn advance(&mut self, view: KaigiMediaView<'_>, generation: u64) {
        self.generation = generation;
        self.seen = (view.roster.epoch, view.ledger_ms);
    }

    /// Authenticate a package and build the stream it opens. The link does not change, so an
    /// invalid package cannot use up a generation.
    fn open(
        &self,
        view: KaigiMediaView<'_>,
        publisher: &AccountId,
        wire: &[u8],
    ) -> Result<(MediaEpoch<Zeroizing<Digest>>, PublicKey, u64)> {
        if wire.len() > MAX_WIRE_BYTES {
            return Err(KaigiMediaError::Frame);
        }
        let Certifier::Peer(certifier) = &self.certifier else {
            return Err(KaigiMediaError::Membership);
        };
        let packet: KeyPacket =
            norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
                .map_err(|_| KaigiMediaError::Frame)?;
        let generation = packet.update.content_key_id;
        let wrapped = &packet.update.gck_wrapped;
        if generation <= self.generation {
            return Err(KaigiMediaError::Replay);
        }
        if packet.update.valid_from_segment != FIRST
            || packet.signing_key.algorithm() != Algorithm::Ed25519
            || packet.issued_ms < view.roster.created_at_ms
            || packet.issued_ms > view.ledger_ms
            || view.ledger_ms - packet.issued_ms > SessionCadence::DURATION_BUDGET_MS
            || wrapped.len() != NONCE_BYTES + KEY_BYTES + AEAD_TAG_BYTES
            || !wrapped.starts_with(&self.nonce(generation)?)
        {
            return Err(KaigiMediaError::Authentication);
        }
        let (nonce, ciphertext) = wrapped.split_at(NONCE_BYTES);
        let raw = Zeroizing::new(
            crypto::unwrap_gck(&self.suite, &self.key, nonce, ciphertext, generation, FIRST)
                .map_err(|_| KaigiMediaError::Authentication)?,
        );
        let key = Zeroizing::new(
            Digest::try_from(&raw[..]).map_err(|_| KaigiMediaError::Authentication)?,
        );
        let channel = group_id(view, publisher, &packet.signing_key, packet.issued_ms, &key)?;
        packet
            .certificate
            .verify(certifier, &channel)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let mut epoch = MediaEpoch::new(
            view,
            channel,
            EncryptionSuite::X25519ChaCha20Poly1305(channel),
            key,
        );
        epoch.cadence = SessionCadence::new(packet.issued_ms);
        // The listener cannot tell when the key was made. It ends with the link at the latest.
        epoch.started = self.started;
        Ok((epoch, packet.signing_key, generation))
    }
}

/// Longest life of one link, and of any group key it carried.
const LINK_MAX_AGE: Duration = Duration::from_millis(SessionCadence::DURATION_BUDGET_MS);

/// Wrapped sender key for exactly one authenticated listener. Retransmit the
/// original bytes on loss. The recipient is local routing information.
pub struct KaigiGroupDelivery {
    /// Owner of the seat that can open the package.
    pub recipient: AccountId,
    /// Bounded Norito package for this listener.
    pub wire: Vec<u8>,
}

/// Single speaker's outgoing group channel. The secret signing key and group
/// content key have the same lifetime and cannot be cloned or persisted.
pub struct KaigiGroupPublisher {
    owner: AccountId,
    links: BTreeMap<AccountId, Link>,
    stream: Stream,
}

/// One group key with everything a listener needs to trust it.
struct Stream {
    epoch: MediaEpoch<(Zeroizing<Digest>, KeyPair)>,
    issued_ms: u64,
}

impl Stream {
    fn new(view: KaigiMediaView<'_>, publisher: &AccountId) -> Result<Self> {
        let signing = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let mut key = Zeroizing::new([0; KEY_BYTES]);
        rand::rngs::SysRng
            .try_fill_bytes(&mut *key)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let channel = group_id(view, publisher, signing.public_key(), view.ledger_ms, &key)?;
        Ok(Self {
            issued_ms: view.ledger_ms,
            epoch: MediaEpoch::new(
                view,
                channel,
                EncryptionSuite::X25519ChaCha20Poly1305(channel),
                (key, signing),
            ),
        })
    }

    /// Wrap the key for one listener.
    fn package(
        &self,
        view: KaigiMediaView<'_>,
        recipient: &AccountId,
        link: &mut Link,
    ) -> Result<KaigiGroupDelivery> {
        let (key, signing) = self.epoch.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
        let Certifier::Own(certifier) = &link.certifier else {
            return Err(KaigiMediaError::Membership);
        };
        let certificate = Signature::try_new(certifier.private_key(), &self.epoch.channel)
            .map_err(|_| KaigiMediaError::Authentication)?;
        link.seen = (view.roster.epoch, view.ledger_ms);
        let wire = encode(&KeyPacket {
            update: link.wrap(key)?,
            issued_ms: self.issued_ms,
            signing_key: signing.public_key().clone(),
            certificate,
        })?;
        Ok(KaigiGroupDelivery {
            recipient: recipient.clone(),
            wire,
        })
    }
}

impl KaigiGroupPublisher {
    /// Distribute a fresh group key to exactly the rest of the roster.
    /// Provide one completed, unused publisher channel for each other member with a media key,
    /// including the host if a participant is speaking. Name a member in `absent` to go on
    /// without it.
    /// On failure discard the handshakes and establish fresh ones.
    ///
    /// # Errors
    /// Rejects missing, duplicate, extra, switched or stale channels, and a room in which nobody
    /// else has a media key.
    /// No partial distribution is returned on a generation or wrapping failure.
    pub fn start(
        view: KaigiMediaView<'_>,
        publisher: &KaigiMediaIdentity,
        channels: Vec<KaigiMediaSession>,
        absent: &[AccountId],
    ) -> Result<(Self, Vec<KaigiGroupDelivery>)> {
        let mut links = BTreeMap::new();
        let (stream, deliveries) = distribute(view, publisher, &mut links, channels, absent)?
            .ok_or(KaigiMediaError::Membership)?;
        let publisher = Self {
            owner: publisher.owner.clone(),
            links,
            stream,
        };
        Ok((publisher, deliveries))
    }

    /// Send the present group key to one more member, over a completed, unused channel.
    ///
    /// Use it for a member that was absent, that lost its receiver, or whose link needs renewal.
    /// Nobody else notices. The member can also open what was said since the key was made, which
    /// is never before it was in the room.
    ///
    /// # Errors
    /// [`KaigiMediaError::Rekey`] means that the key is over, so [`Self::rekey`] is due. Otherwise
    /// as [`Self::start`].
    pub fn admit(
        &mut self,
        view: KaigiMediaView<'_>,
        mut channel: KaigiMediaSession,
    ) -> Result<KaigiGroupDelivery> {
        self.stream.epoch.authorize(view)?;
        if channel.local != self.owner {
            return Err(KaigiMediaError::Membership);
        }
        let mut link = Link::new(view, &mut channel, true)?;
        let delivery = self.stream.package(view, &channel.peer, &mut link)?;
        self.links.insert(channel.peer, link);
        Ok(delivery)
    }

    /// Members who need a new handshake before the next [`Self::rekey`]: those without a link,
    /// and those whose link is older than `age`. A link never lasts longer than five minutes.
    ///
    /// Ask with a shorter age between changes of the roster, and renew a few links at a time.
    /// Otherwise all links of a large room end in the same moment.
    ///
    /// # Errors
    /// Rejects an inactive call, and a view in which the speaker has no media key.
    pub fn unlinked(&self, view: KaigiMediaView<'_>, age: Duration) -> Result<Vec<AccountId>> {
        view.validate()?;
        view.place(&self.owner)?;
        Ok(view
            .parties()
            .filter(|peer| **peer != self.owner && !self.linked(view, peer, age))
            .cloned()
            .collect())
    }

    /// Whether `peer` has a link younger than `age`, so that [`Self::rekey`] reaches it.
    pub(super) fn linked(&self, view: KaigiMediaView<'_>, peer: &AccountId, age: Duration) -> bool {
        self.links
            .get(peer)
            .is_some_and(|link| link.holds(view, &self.owner, peer, age))
    }

    /// Replace the group key for the roster in `view`.
    ///
    /// Call it after every change of the roster, and when [`Self::seal`] answers
    /// [`KaigiMediaError::Rekey`]. Provide a completed, unused channel for each member that
    /// [`Self::unlinked`] names, or name it in `absent`. A channel for a linked member replaces
    /// the link. Send the returned packages before the first new frame.
    ///
    /// # Errors
    /// [`KaigiMediaError::Rekey`] means that a member has neither a link nor a place in `absent`.
    /// Nobody is sent a key in that case, and the links that hold remain.
    /// [`KaigiMediaError::Membership`] also means that no other member has a media key now.
    /// Otherwise as [`Self::start`].
    pub fn rekey(
        &mut self,
        view: KaigiMediaView<'_>,
        publisher: &KaigiMediaIdentity,
        fresh: Vec<KaigiMediaSession>,
        absent: &[AccountId],
    ) -> Result<Vec<KaigiGroupDelivery>> {
        if publisher.owner != self.owner {
            return Err(KaigiMediaError::Membership);
        }
        let (stream, deliveries) = distribute(view, publisher, &mut self.links, fresh, absent)?
            .ok_or(KaigiMediaError::Rekey)?;
        self.stream = stream;
        Ok(deliveries)
    }

    /// Seal one frame. Send the exact returned bytes to every listener.
    ///
    /// # Errors
    /// Rejects stale membership, expired or exhausted epochs, invalid lengths
    /// and encryption or signing failures.
    pub fn seal(&mut self, view: KaigiMediaView<'_>, plaintext: &[u8]) -> Result<Vec<u8>> {
        let epoch = &mut self.stream.epoch;
        epoch.authorize(view)?;
        let frame = epoch.encrypt(plaintext, |keys| &keys.0)?;
        let (_, signing) = epoch.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
        let signature = Signature::try_new(
            signing.private_key(),
            &signed_digest(&epoch.channel, &frame)?,
        )
        .map_err(|_| KaigiMediaError::Authentication)?;
        encode(&SignedFrame { frame, signature })
    }

    #[cfg(test)]
    pub(super) fn spend_payload_for_test(&mut self) {
        self.stream
            .epoch
            .cadence
            .set_total_payload_bytes(SessionCadence::PAYLOAD_BUDGET_BYTES);
    }

    /// Permanently discard this speaker's signing key, content key and links.
    pub fn revoke(&mut self) {
        self.stream.epoch.revoke();
        self.links.clear();
    }
}

/// Make a group key and wrap it for every other party in `view` with a link. Returns `None` while
/// a party is neither linked nor named in `absent`.
fn distribute(
    view: KaigiMediaView<'_>,
    publisher: &KaigiMediaIdentity,
    links: &mut BTreeMap<AccountId, Link>,
    fresh: Vec<KaigiMediaSession>,
    absent: &[AccountId],
) -> Result<Option<(Stream, Vec<KaigiGroupDelivery>)>> {
    view.local(publisher)?;
    if view.roster.parties < 2 {
        return Err(KaigiMediaError::Membership);
    }
    links.retain(|peer, link| link.holds(view, &publisher.owner, peer, LINK_MAX_AGE));
    let mut added = BTreeMap::new();
    for mut session in fresh {
        if session.local != publisher.owner {
            return Err(KaigiMediaError::Membership);
        }
        let link = Link::new(view, &mut session, true)?;
        if added.insert(session.peer.clone(), link).is_some() {
            return Err(KaigiMediaError::Membership);
        }
    }
    links.append(&mut added);
    let absent: BTreeSet<_> = absent.iter().collect();
    // Every link joins this seat to another current party.
    if view.parties().any(|party| {
        *party != publisher.owner && !links.contains_key(party) && !absent.contains(party)
    }) {
        return Ok(None);
    }
    let mut stream = Stream::new(view, &publisher.owner)?;
    // A listener drops the stream with its link. Stop here first, with the oldest one.
    if let Some(oldest) = links.values().map(|link| link.started).min() {
        stream.epoch.started = oldest;
    }
    let deliveries = links
        .iter_mut()
        .map(|(recipient, link)| stream.package(view, recipient, link))
        .collect::<Result<_>>()?;
    Ok(Some((stream, deliveries)))
}

/// A listener's authenticated, replay-protected stream from a single speaker.
pub struct KaigiGroupReceiver {
    publisher: AccountId,
    viewer: AccountId,
    link: Link,
    epoch: MediaEpoch<Zeroizing<Digest>>,
    signing_key: PublicKey,
}

impl KaigiGroupReceiver {
    /// Install a key package delivered to the listener via its viewer channel.
    /// Success irrevocably consumes the pairwise keys. An invalid packet cannot
    /// consume a valid handshake. Use [`Self::renew`] if there is a receiver for the speaker.
    ///
    /// # Errors
    /// Rejects stale views, a channel to another speaker, forged or replayed packages,
    /// used pairwise sessions and invalid or expired sender certificates.
    pub fn accept(
        view: KaigiMediaView<'_>,
        publisher: &AccountId,
        session: &mut KaigiMediaSession,
        wire: &[u8],
    ) -> Result<Self> {
        if session.peer != *publisher {
            return Err(KaigiMediaError::Membership);
        }
        let mut link = Link::new(view, session, false)?;
        let (epoch, signing_key, generation) = link.open(view, publisher, wire)?;
        link.advance(view, generation);
        session.revoke();
        Ok(Self {
            publisher: publisher.clone(),
            viewer: session.local.clone(),
            link,
            epoch,
            signing_key,
        })
    }

    /// Replace the link after a new handshake with the same speaker.
    ///
    /// Prefer this to a second [`Self::accept`]. The speaker may have sent the group key this
    /// receiver has already, and only the receiver knows which frames it has opened with it.
    ///
    /// # Errors
    /// As [`Self::accept`]. A failure leaves the receiver as it was.
    pub fn renew(
        &mut self,
        view: KaigiMediaView<'_>,
        session: &mut KaigiMediaSession,
        wire: &[u8],
    ) -> Result<()> {
        let mut next = Self::accept(view, &self.publisher, session, wire)?;
        if next.epoch.channel == self.epoch.channel {
            next.epoch.received = self.epoch.received;
            next.epoch.cadence = self.epoch.cadence;
        }
        *self = next;
        Ok(())
    }

    /// Install the speaker's next group key over the existing link.
    ///
    /// # Errors
    /// [`KaigiMediaError::Rekey`] means that the link has ended and the speaker has to shake hands
    /// again. A forged, repeated or foreign package changes nothing.
    pub fn rekey(&mut self, view: KaigiMediaView<'_>, wire: &[u8]) -> Result<()> {
        view.validate()?;
        if !self.linked(view) {
            return Err(KaigiMediaError::Rekey);
        }
        let (epoch, signing_key, generation) = self.link.open(view, &self.publisher, wire)?;
        self.link.advance(view, generation);
        self.epoch = epoch;
        self.signing_key = signing_key;
        Ok(())
    }

    /// Whether the link holds, so that this receiver has the speaker's key or can still get it.
    pub(super) fn linked(&self, view: KaigiMediaView<'_>) -> bool {
        self.link
            .holds(view, &self.publisher, &self.viewer, LINK_MAX_AGE)
    }

    /// Owner of the speaker's seat.
    #[must_use]
    pub const fn publisher(&self) -> &AccountId {
        &self.publisher
    }

    /// Verify the speaker signature and decrypt a fresh frame. Lost frames are
    /// allowed. An invalid signature or ciphertext never advances the cursor.
    ///
    /// # Errors
    /// Rejects stale membership, expired epochs, malformed frames, replays,
    /// listener forgeries and frames from another speaker or group.
    pub fn open(&mut self, view: KaigiMediaView<'_>, wire: &[u8]) -> Result<Vec<u8>> {
        self.epoch.authorize(view)?;
        if wire.len() > MAX_WIRE_BYTES {
            return Err(KaigiMediaError::Frame);
        }
        let packet: SignedFrame =
            norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
                .map_err(|_| KaigiMediaError::Frame)?;
        packet
            .signature
            .verify(
                &self.signing_key,
                &signed_digest(&self.epoch.channel, &packet.frame)?,
            )
            .map_err(|_| KaigiMediaError::Authentication)?;
        self.epoch.decrypt(&packet.frame, |key| key)
    }

    /// Permanently discard this listener's copy of the group key and its link.
    pub fn revoke(&mut self) {
        self.epoch.revoke();
        self.link.continuity = Continuity::ended();
    }
}

#[cfg(test)]
mod tests;
