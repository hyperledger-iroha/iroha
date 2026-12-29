//! Kaigi calls: certified membership, encrypted media and payment for service.
//!
//! - [`certified`] reads who is in a call from proven ledger rows.
//! - [`room`] runs the media of a whole call for one member. Start here.
//! - This module sets up an encrypted channel between two members, and [`group`] one encrypted
//!   stream from a speaker to everyone else. Any transport can carry the bytes.
//! - [`route`] lets a call host admit members to a Kaigi hub behind a `SoraNet` relay.
//! - [`usage`] lets a member acknowledge the service it received, and a host claim payment for it.
//!
//! # Who a peer is
//!
//! A member is named by the *owner* of its seat, the account that first joined. That name stays
//! the same when the account's ID is rekeyed. What speaks for the member in media is its *media
//! key*, which the member's signing account put on the ledger for this call
//! ([`SetKaigiMediaKeyV1`]). No account key is needed while a call runs, so an account behind a
//! hardware wallet or a multisig can take part.
//!
//! The ledger stores the hash of a media key and no proof that the member holds it. A handshake
//! therefore signs both owners along with both keys. A member who names somebody else's key
//! cannot answer for it, and harms nobody but itself.
//!
//! # What keeps a channel valid
//!
//! Every operation takes a [`KaigiMediaView`], the membership at current committed time. Both
//! endpoints must authenticate it themselves and never take it from a peer. A join, a departure
//! or a changed media key starts a new roster epoch, and an old channel answers
//! [`KaigiMediaError::Rekey`]. Drop all channels when trusted state is no longer available.
//!
//! Both endpoints sign their ephemeral X25519 and ML-KEM-768 contributions with their
//! media key and a one-use Ed25519 key. This hybrid agreement protects recorded traffic.
//! Authentication still depends on the selected media keys and Ed25519 group signatures.
//! Media and session secrets stay off the ledger. Validators see the members in both modes.

pub mod certified;
pub mod group;
pub mod live;
pub mod room;
pub mod route;
#[cfg(feature = "kaigi-soranet")]
pub mod soranet;
pub mod usage;

use std::{collections::BTreeMap, sync::Arc};

use iroha_crypto::{
    Algorithm, KeyPair, PublicKey, Signature,
    hybrid::{self, HybridKemCiphertext, HybridKeyPair, HybridPublicKey, HybridSuite},
    native_commitment::{NativeCommitmentDomainV1, NativeCommitmentFrameV1},
    streaming::SessionCadence,
};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::kaigi_session::SetKaigiMediaKeyV1,
    kaigi::{
        KaigiId, KaigiPrivacyMode, KaigiStatus,
        session::{KaigiCallV1, KaigiMediaKeyIdV1, KaigiRosterPageV1},
    },
    soranet::kaigi_route::KaigiRouteError,
};
use norito::{
    derive::{Decode, Encode},
    streaming::{CapabilityRole, EncryptionSuite, crypto},
};
use zeroize::{Zeroize, Zeroizing};

/// Maximum plaintext in one encrypted media frame. Fragment larger inputs first.
pub const KAIGI_MEDIA_MAX_BYTES: usize = 48 * 1024;
const MAX_WIRE_BYTES: usize = 64 * 1024;
const AEAD_TAG_BYTES: usize = 16;
type Digest = [u8; 32];

/// Failures reported without disclosing account, roster or transport key material.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum KaigiMediaError {
    /// The call is outside its active interval or has ended.
    #[error("inactive Kaigi call")]
    Inactive,
    /// A party is absent, or the roster is inconsistent.
    #[error("unresolved Kaigi membership")]
    Membership,
    /// The member's seat names no media key, or this endpoint holds another one. The member puts
    /// a key on the ledger with [`KaigiMediaIdentity::install`].
    #[error("the Kaigi seat does not name this media key")]
    MediaKey,
    /// An invalidated channel requires fresh authenticated key exchange.
    #[error("Kaigi session must be rekeyed")]
    Rekey,
    /// The peer or a frame could not be authenticated.
    #[error("Kaigi authentication failed")]
    Authentication,
    /// The viewer must first authenticate a frame from this publisher.
    #[error("waiting for Kaigi publisher key confirmation")]
    AwaitingPublisher,
    /// The sequence number is stale or repeated.
    #[error("stale Kaigi media sequence")]
    Replay,
    /// A voucher or deposit does not belong to this call, member or tariff.
    #[error("invalid Kaigi usage")]
    Usage,
    /// The service exceeds a local spending limit or what the deposit can pay.
    #[error("Kaigi usage budget exceeded")]
    Budget,
    /// A Norito frame is malformed or exceeds the media bounds.
    #[error("invalid Kaigi media frame")]
    Frame,
    /// A route credential is invalid.
    #[error(transparent)]
    Route(#[from] KaigiRouteError),
}

type Result<T> = std::result::Result<T, KaigiMediaError>;

fn commit(role: &'static [u8], fields: &[&[u8]]) -> Result<Digest> {
    NativeCommitmentFrameV1::new(
        NativeCommitmentDomainV1 {
            catalog: b"iroha-kaigi-first-release-v1",
            protocol: b"kaigi-media-v1",
            role,
            phase: b"transcript",
            level: 0,
            index: 0,
            counter: 0,
        },
        fields,
    )
    .map(|frame| *frame.digest().as_bytes())
    .map_err(|_| KaigiMediaError::Frame)
}

/// This endpoint's own place in one call: the owner of its seat and the media key it uses.
///
/// Make a new identity for every call, and a new one after the account was rekeyed. Someone who
/// held the old account key could have named a media key of their own.
#[derive(Clone)]
pub struct KaigiMediaIdentity {
    owner: AccountId,
    key: KeyPair,
}

impl KaigiMediaIdentity {
    /// Make an identity with a fresh Ed25519 media key.
    ///
    /// # Errors
    /// Fails when the operating system provides no randomness.
    pub fn generate(owner: AccountId) -> Result<Self> {
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .map(|key| Self { owner, key })
            .map_err(|_| KaigiMediaError::Authentication)
    }

    /// Use a media key the application keeps. Every signature algorithm works.
    #[must_use]
    pub const fn new(owner: AccountId, key: KeyPair) -> Self {
        Self { owner, key }
    }

    /// Account that first took the seat, or the host that created the call.
    #[must_use]
    pub const fn owner(&self) -> &AccountId {
        &self.owner
    }

    /// Public half of the media key.
    #[must_use]
    pub fn media_key(&self) -> &PublicKey {
        self.key.public_key()
    }

    /// Instruction that puts the media key on the ledger. The seat's current signing account
    /// submits it. A member can do so in the same transaction as the join.
    #[must_use]
    pub fn install(&self, call: KaigiId) -> SetKaigiMediaKeyV1 {
        SetKaigiMediaKeyV1::install(call, self.media_key())
    }

    fn seal(&self, digest: &Digest) -> Result<Seal> {
        let signature = Signature::try_new(self.key.private_key(), digest)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let (algorithm, media_key) = self.media_key().to_bytes();
        Ok(Seal {
            algorithm: algorithm as u8,
            media_key: media_key.to_vec(),
            signature: signature.payload().to_vec(),
        })
    }
}

/// A media key and its signature over one digest, as plain bytes. Norito frames each byte of the
/// ledger's own key and signature types, which would double every post-quantum handshake.
#[derive(Clone, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::SealV1")]
struct Seal {
    algorithm: u8,
    media_key: Vec<u8>,
    signature: Vec<u8>,
}

impl Seal {
    fn key(&self) -> Result<PublicKey> {
        Algorithm::try_from(self.algorithm)
            .ok()
            .and_then(|algorithm| PublicKey::from_bytes(algorithm, &self.media_key).ok())
            .ok_or(KaigiMediaError::Authentication)
    }

    /// Check that the media key a seat names made the signature.
    fn verify(&self, signer: &KaigiMediaKeyIdV1, digest: &Digest) -> Result<()> {
        let key = self.key()?;
        if KaigiMediaKeyIdV1::new(&key) != *signer {
            return Err(KaigiMediaError::Authentication);
        }
        Signature::from_bytes(&self.signature)
            .verify(&key, digest)
            .map_err(|_| KaigiMediaError::Authentication)
    }
}

/// The media key of one seat, and the roster epoch in which the seat last changed.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Place {
    key: KaigiMediaKeyIdV1,
    since: u64,
}

/// Cached binding of one authenticated membership snapshot. Rebuild this
/// snapshot whenever the call or its roster changes.
#[derive(Clone)]
pub struct KaigiMediaRoster {
    digest: Digest,
    epoch: u64,
    // Local to one uninterrupted series of certified reads. Never transmitted
    // or mixed into the digest shared by independent endpoints.
    continuity: Option<Arc<()>>,
    instance: Digest,
    host: AccountId,
    members: BTreeMap<AccountId, Option<Place>>,
    parties: usize,
    created_at_ms: u64,
    expires_at_ms: u64,
    live: bool,
}

impl KaigiMediaRoster {
    /// Bind the header of a call and all its roster pages.
    ///
    /// The SDK does not verify where the rows come from. Use
    /// [`certified::CertifiedKaigiMediaRoster`], unless the application has its own proof of
    /// committed state. Both privacy modes work the same way.
    ///
    /// # Errors
    /// Rejects a header or page that breaks its own bounds, a missing or extra page, and an owner
    /// with two seats.
    pub fn from_call(
        network: &NetworkId,
        call: &KaigiCallV1,
        pages: &BTreeMap<u16, KaigiRosterPageV1>,
    ) -> Result<Self> {
        call.check(network)
            .map_err(|_| KaigiMediaError::Membership)?;
        if pages.len() != call.pages.iter().filter(|seats| **seats != 0).count() {
            return Err(KaigiMediaError::Membership);
        }
        let place = |key: Option<KaigiMediaKeyIdV1>, since| key.map(|key| Place { key, since });
        let mut members = BTreeMap::from([(call.host.clone(), place(call.host_media_key, 0))]);
        for (number, page) in pages {
            page.check(call, *number)
                .map_err(|_| KaigiMediaError::Membership)?;
            for seat in &page.seats {
                let entry = place(seat.media_key, seat.epoch);
                if members.insert(seat.owner.clone(), entry).is_some() {
                    return Err(KaigiMediaError::Membership);
                }
            }
        }
        // The epoch alone names one exact roster of this instance. The seats are bound as well,
        // so that two endpoints with different rows can never agree on a channel.
        let mut seats = Vec::with_capacity(members.len() * SEAT_BYTES);
        for (owner, place) in &members {
            bind_seat(&mut seats, owner, place.as_ref());
        }
        let instance = *call.instance.as_ref();
        let digest = commit(
            b"roster",
            &[
                &instance,
                &call.epoch.to_le_bytes(),
                &[u8::from(call.privacy_mode == KaigiPrivacyMode::ZkRosterV1)],
                &seats,
            ],
        )?;
        Ok(Self {
            digest,
            epoch: call.epoch,
            continuity: None,
            instance,
            host: call.host.clone(),
            parties: members.values().flatten().count(),
            members,
            created_at_ms: call.created_at_ms,
            expires_at_ms: call.expires_at_ms(),
            live: call.status == KaigiStatus::Active && call.ended_at_ms.is_none(),
        })
    }

    /// Pair this snapshot with current trusted committed time for one operation.
    #[must_use]
    pub fn at(&self, ledger_ms: u64) -> KaigiMediaView<'_> {
        KaigiMediaView {
            roster: self,
            ledger_ms,
        }
    }
}

const SEAT_BYTES: usize = 50 + 1 + 32 + 8;

fn bind_seat(out: &mut Vec<u8>, owner: &AccountId, place: Option<&Place>) {
    out.extend_from_slice(owner.id_bytes().as_bytes());
    out.push(u8::from(place.is_some()));
    out.extend_from_slice(place.map_or(&[0; 32], |place| place.key.as_ref()));
    out.extend_from_slice(&place.map_or(0, |place| place.since).to_le_bytes());
}

/// Trusted authorization input for each handshake step and media frame.
#[derive(Clone, Copy)]
pub struct KaigiMediaView<'a> {
    roster: &'a KaigiMediaRoster,
    ledger_ms: u64,
}

impl<'a> KaigiMediaView<'a> {
    /// Owners of all seats, including the host, in account order.
    pub fn members(self) -> impl ExactSizeIterator<Item = &'a AccountId> {
        self.roster.members.keys()
    }

    /// Members that can take part in media, because their seat names a media key.
    pub fn parties(self) -> impl Iterator<Item = &'a AccountId> {
        self.roster
            .members
            .iter()
            .filter_map(|(owner, place)| place.is_some().then_some(owner))
    }

    /// Account that created the call.
    #[must_use]
    pub fn host(self) -> &'a AccountId {
        &self.roster.host
    }

    /// Committed time of the snapshot.
    #[must_use]
    pub const fn ledger_ms(self) -> u64 {
        self.ledger_ms
    }

    fn validate(self) -> Result<()> {
        if !self.roster.live
            || !(self.roster.created_at_ms..self.roster.expires_at_ms).contains(&self.ledger_ms)
        {
            return Err(KaigiMediaError::Inactive);
        }
        Ok(())
    }

    fn place(self, owner: &AccountId) -> Result<&'a Place> {
        self.roster
            .members
            .get(owner)
            .ok_or(KaigiMediaError::Membership)?
            .as_ref()
            .ok_or(KaigiMediaError::MediaKey)
    }

    /// Check that this endpoint holds the key its own seat names.
    fn local(self, identity: &KaigiMediaIdentity) -> Result<()> {
        self.validate()?;
        if self.place(&identity.owner)?.key != KaigiMediaKeyIdV1::new(identity.media_key()) {
            return Err(KaigiMediaError::MediaKey);
        }
        Ok(())
    }

    fn pair(self, publisher: &AccountId, viewer: &AccountId) -> Result<Digest> {
        self.ordered(b"ordered-peers", &self.roster.digest, publisher, viewer)
    }

    /// Identity of two seats that other members' comings and goings do not change.
    fn seats(self, publisher: &AccountId, viewer: &AccountId) -> Result<Digest> {
        self.ordered(b"ordered-seats", &self.roster.instance, publisher, viewer)
    }

    /// Name of one present seat that tells an outsider neither the call nor the owner.
    fn seat_tag(self, owner: &AccountId) -> Result<Digest> {
        let mut seat = Vec::with_capacity(SEAT_BYTES);
        bind_seat(&mut seat, owner, Some(self.place(owner)?));
        commit(b"seat-tag", &[&self.roster.instance, &seat])
    }

    fn ordered(
        self,
        role: &'static [u8],
        scope: &Digest,
        publisher: &AccountId,
        viewer: &AccountId,
    ) -> Result<Digest> {
        if publisher == viewer {
            return Err(KaigiMediaError::Membership);
        }
        let mut seats = Vec::with_capacity(2 * SEAT_BYTES);
        bind_seat(&mut seats, publisher, Some(self.place(publisher)?));
        bind_seat(&mut seats, viewer, Some(self.place(viewer)?));
        commit(role, &[scope, &seats])
    }
}

/// A gap in the certified reads must break a channel, even when the next roster contains exactly
/// the same members. Pointer identity is process-local.
#[derive(Clone)]
struct Continuity(Option<Arc<()>>);

impl Continuity {
    fn new(view: KaigiMediaView<'_>) -> Self {
        Self(view.roster.continuity.clone())
    }

    /// A series that no view continues.
    fn ended() -> Self {
        Self(Some(Arc::new(())))
    }

    fn holds(&self, view: KaigiMediaView<'_>) -> bool {
        match (&self.0, &view.roster.continuity) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

struct MediaBinding {
    digest: Digest,
    continuity: Continuity,
}

impl MediaBinding {
    fn new(view: KaigiMediaView<'_>) -> Self {
        Self {
            digest: view.roster.digest,
            continuity: Continuity::new(view),
        }
    }

    fn check(&self, view: KaigiMediaView<'_>) -> Result<()> {
        view.validate()?;
        if !self.continuity.holds(view) || self.digest != view.roster.digest {
            return Err(KaigiMediaError::Rekey);
        }
        Ok(())
    }
}

const MEDIA_KEM: HybridSuite = HybridSuite::X25519MlKem768ChaCha20Poly1305;

/// The publisher offers a fresh hybrid public key. The viewer encapsulates to it exactly
/// once per answer. There is no suite negotiation or classical-only key material.
#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::HybridUpdateV1")]
struct HybridUpdate {
    offer_id: Digest,
    answer: bool,
    x25519: Digest,
    ml_kem: Vec<u8>,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::SignedHybridUpdateV1")]
struct SignedUpdate {
    update: HybridUpdate,
    signing_key: PublicKey,
    proof: Signature,
    seal: Seal,
}

fn encode<T: norito::core::NoritoSerialize>(value: &T) -> Result<Vec<u8>> {
    let wire = norito::encode_canonical(value).map_err(|_| KaigiMediaError::Frame)?;
    if wire.len() > MAX_WIRE_BYTES {
        return Err(KaigiMediaError::Frame);
    }
    Ok(wire)
}

impl SignedUpdate {
    fn decode(wire: &[u8]) -> Result<Self> {
        if wire.len() > MAX_WIRE_BYTES {
            return Err(KaigiMediaError::Frame);
        }
        norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
            .map_err(|_| KaigiMediaError::Frame)
    }

    fn certificate(key: &PublicKey, update: &HybridUpdate) -> Result<Digest> {
        commit(
            b"x25519-mlkem768-update",
            &[&encode(key)?, &encode(update)?],
        )
    }

    /// The certified media key and the one-use key both sign the full contribution.
    fn issue(signer: &KaigiMediaIdentity, update: HybridUpdate) -> Result<(Self, KeyPair)> {
        let ephemeral = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let signing_key = ephemeral.public_key().clone();
        let digest = Self::certificate(&signing_key, &update)?;
        let proof = Signature::try_new(ephemeral.private_key(), &digest)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let seal = signer.seal(&digest)?;
        Ok((
            Self {
                update,
                signing_key,
                proof,
                seal,
            },
            ephemeral,
        ))
    }

    fn verify(&self, signer: &KaigiMediaKeyIdV1, id: Digest, answer: bool) -> Result<()> {
        if self.update.offer_id != id
            || self.update.answer != answer
            || self.signing_key.algorithm() != Algorithm::Ed25519
        {
            return Err(KaigiMediaError::Authentication);
        }
        let digest = Self::certificate(&self.signing_key, &self.update)?;
        self.seal.verify(signer, &digest)?;
        self.proof
            .verify(&self.signing_key, &digest)
            .map_err(|_| KaigiMediaError::Authentication)
    }
}

/// A single-use publisher handshake. Dropping it discards both ephemeral secrets.
pub struct KaigiMediaOffer {
    recipient: HybridKeyPair,
    binding: MediaBinding,
    ledger_ms: u64,
    id: Digest,
    ends: Ends,
    signer: KeyPair,
}

/// The two ends of a channel, as this endpoint sees them.
struct Ends {
    local: AccountId,
    peer: AccountId,
    peer_key: KaigiMediaKeyIdV1,
}

impl KaigiMediaOffer {
    /// Start a fresh bidirectional channel and return the offer bytes to send.
    ///
    /// # Errors
    /// Rejects inactive calls, a peer that is not in the call or names no media key, an identity
    /// that differs from this endpoint's seat, and key generation or signing failures.
    pub fn start(
        view: KaigiMediaView<'_>,
        publisher: &KaigiMediaIdentity,
        viewer: &AccountId,
    ) -> Result<(Self, Vec<u8>)> {
        view.local(publisher)?;
        let pair = view.pair(&publisher.owner, viewer)?;
        let recipient = HybridKeyPair::try_generate(&mut rand::rngs::SysRng)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let x25519 = recipient.public().x25519_bytes();
        let ml_kem = recipient.public().kyber_bytes().to_vec();
        let id = commit(b"hybrid-offer", &[&pair, &x25519, &ml_kem])?;
        let (offer, signer) = SignedUpdate::issue(
            publisher,
            HybridUpdate {
                offer_id: id,
                answer: false,
                x25519,
                ml_kem,
            },
        )?;
        let wire = encode(&offer)?;
        Ok((
            Self {
                recipient,
                binding: MediaBinding::new(view),
                ledger_ms: view.ledger_ms,
                id,
                ends: Ends {
                    local: publisher.owner.clone(),
                    peer: viewer.clone(),
                    peer_key: view.place(viewer)?.key,
                },
                signer,
            },
            wire,
        ))
    }

    /// Owner of the seat the offer addresses.
    #[must_use]
    pub const fn peer(&self) -> &AccountId {
        &self.ends.peer
    }

    /// Consume the outstanding offer and verify the intended viewer's response.
    ///
    /// # Errors
    /// Rejects stale membership, altered answers and answers for another offer.
    pub fn finish(self, view: KaigiMediaView<'_>, answer: &[u8]) -> Result<KaigiMediaSession> {
        self.binding.check(view)?;
        if view.ledger_ms < self.ledger_ms {
            return Err(KaigiMediaError::Rekey);
        }
        let answer = SignedUpdate::decode(answer)?;
        answer.verify(&self.ends.peer_key, self.id, true)?;
        let ciphertext =
            HybridKemCiphertext::from_parts(answer.update.x25519, &answer.update.ml_kem)
                .map_err(|_| KaigiMediaError::Authentication)?;
        let secret = hybrid::decapsulate(MEDIA_KEM, &ciphertext, self.recipient.secret())
            .map_err(|_| KaigiMediaError::Authentication)?;
        KaigiMediaSession::establish(
            &secret,
            view,
            &answer,
            self.ends,
            Certifier::Own(self.signer),
        )
    }
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::MediaFrameV1")]
struct MediaFrame {
    sequence: u64,
    ciphertext: Vec<u8>,
}

/// What vouches for the group keys that a channel carries: the publisher's one-use key, which its
/// media key signed in the handshake. So a group key needs no post-quantum signature of its own.
#[derive(Clone)]
enum Certifier {
    /// This endpoint is the publisher.
    Own(KeyPair),
    /// The other endpoint is.
    Peer(PublicKey),
}

/// Bidirectional, in-memory channel for two authenticated Kaigi participants.
/// Sequence numbers and transport keys cannot be cloned or restored.
pub struct KaigiMediaSession {
    local: AccountId,
    peer: AccountId,
    certifier: Certifier,
    epoch: MediaEpoch<Zeroizing<[Digest; 2]>>,
}

/// Common lifetime and frame processing for a pair or one group speaker.
/// Authorization always precedes access to key material.
struct MediaEpoch<K> {
    cadence: SessionCadence,
    started: std::time::Instant,
    binding: MediaBinding,
    channel: Digest,
    suite: EncryptionSuite,
    keys: Option<K>,
    ledger_ms: u64,
    sent: u64,
    received: u64,
}

impl KaigiMediaSession {
    /// Authenticate a publisher's offer and return a fresh session and answer.
    /// A repeated offer always yields new keys. A viewer cannot transmit until
    /// it authenticates the publisher's first frame with the new keys. Keep a
    /// replacement channel pending until that confirmation succeeds.
    ///
    /// # Errors
    /// Rejects inactive, malformed, wrongly addressed or unauthenticated offers.
    pub fn accept(
        view: KaigiMediaView<'_>,
        viewer: &KaigiMediaIdentity,
        publisher: &AccountId,
        wire: &[u8],
    ) -> Result<(Self, Vec<u8>)> {
        view.local(viewer)?;
        let pair = view.pair(publisher, &viewer.owner)?;
        let offer = SignedUpdate::decode(wire)?;
        let id = commit(
            b"hybrid-offer",
            &[&pair, &offer.update.x25519, &offer.update.ml_kem],
        )?;
        let ends = Ends {
            local: viewer.owner.clone(),
            peer: publisher.clone(),
            peer_key: view.place(publisher)?.key,
        };
        offer.verify(&ends.peer_key, id, false)?;
        let public = HybridPublicKey::from_bytes(offer.update.x25519, &offer.update.ml_kem)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let (ciphertext, secret) = hybrid::encapsulate(MEDIA_KEM, &public, &mut rand::rngs::SysRng)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let (answer, _) = SignedUpdate::issue(
            viewer,
            HybridUpdate {
                offer_id: id,
                answer: true,
                x25519: *ciphertext.ephemeral_public(),
                ml_kem: ciphertext.kyber_ciphertext().to_vec(),
            },
        )?;
        let wire = encode(&answer)?;
        let certifier = Certifier::Peer(offer.signing_key);
        let session = Self::establish(&secret, view, &answer, ends, certifier)?;
        Ok((session, wire))
    }

    fn establish(
        secret: &hybrid::DerivedSecret,
        view: KaigiMediaView<'_>,
        answer: &SignedUpdate,
        ends: Ends,
        certifier: Certifier,
    ) -> Result<Self> {
        // The hybrid KDF binds the two public contributions. The signed answer also
        // binds the offer ID (including the certified pair) into every frame's AAD.
        let channel = SignedUpdate::certificate(&answer.signing_key, &answer.update)?;
        let role = match &certifier {
            Certifier::Own(_) => CapabilityRole::Publisher,
            Certifier::Peer(_) => CapabilityRole::Viewer,
        };
        let shared = Zeroizing::new(secret.encryption_key());
        let mut keys = crypto::derive_transport_keys_for_role(&shared[..], role)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let directional = Zeroizing::new([keys.send, keys.recv]);
        keys.send.zeroize();
        keys.recv.zeroize();
        Ok(Self {
            local: ends.local,
            peer: ends.peer,
            certifier,
            // Only the chunk cipher and nonce size are selected here. Key agreement
            // is complete and the peer cannot select a suite on the wire.
            epoch: MediaEpoch::new(
                view,
                channel,
                EncryptionSuite::X25519ChaCha20Poly1305(channel),
                directional,
            ),
        })
    }

    /// Owner of the seat at the other end. The handshake proved its media key.
    #[must_use]
    pub const fn peer(&self) -> &AccountId {
        &self.peer
    }

    /// Whether this endpoint made the offer.
    const fn publishes(&self) -> bool {
        matches!(self.certifier, Certifier::Own(_))
    }

    /// Irrevocably discard both directional keys, including on loss of trusted state.
    pub fn revoke(&mut self) {
        self.epoch.revoke();
    }

    /// Encrypt and authenticate a nonempty payload for the peer.
    ///
    /// # Errors
    /// Rejects unconfirmed viewer channels, stale membership, oversized frames,
    /// exhausted counters and crypto failures.
    pub fn seal(&mut self, view: KaigiMediaView<'_>, plaintext: &[u8]) -> Result<Vec<u8>> {
        self.epoch.authorize(view)?;
        if !self.publishes() && self.epoch.received == 0 {
            return Err(KaigiMediaError::AwaitingPublisher);
        }
        encode(&self.epoch.encrypt(plaintext, |keys| &keys[0])?)
    }

    /// Authenticate and decrypt the next frame. Gaps are allowed for packet
    /// loss. Late frames are discarded, and forgeries never advance the counter.
    ///
    /// # Errors
    /// Rejects revoked sessions, malformed, replayed and unauthenticated frames.
    pub fn open(&mut self, view: KaigiMediaView<'_>, wire: &[u8]) -> Result<Vec<u8>> {
        self.epoch.authorize(view)?;
        if wire.len() > MAX_WIRE_BYTES {
            return Err(KaigiMediaError::Frame);
        }
        let frame: MediaFrame =
            norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
                .map_err(|_| KaigiMediaError::Frame)?;
        self.epoch.decrypt(&frame, |keys| &keys[1])
    }
}

impl<K> MediaEpoch<K> {
    fn new(view: KaigiMediaView<'_>, channel: Digest, suite: EncryptionSuite, keys: K) -> Self {
        Self {
            cadence: SessionCadence::new(view.ledger_ms),
            started: std::time::Instant::now(),
            binding: MediaBinding::new(view),
            channel,
            suite,
            keys: Some(keys),
            ledger_ms: view.ledger_ms,
            sent: 0,
            received: 0,
        }
    }

    fn revoke(&mut self) {
        self.keys = None;
    }

    fn authorize(&mut self, view: KaigiMediaView<'_>) -> Result<()> {
        if self.keys.is_none() || view.ledger_ms < self.ledger_ms {
            self.revoke();
            return Err(KaigiMediaError::Rekey);
        }
        if let Err(error) = self.binding.check(view) {
            self.revoke();
            return Err(error);
        }
        self.ledger_ms = view.ledger_ms;
        self.charge_payload(0)
    }

    // Each channel has a single traffic-key epoch. Limit it by
    // both clocks, so a quiet chain cannot extend the local key lifetime.
    fn charge_payload(&mut self, size: usize) -> Result<()> {
        self.cadence
            .record_payload_bytes(u64::try_from(size).unwrap_or(u64::MAX));
        if self.cadence.required_key_counter(self.ledger_ms) > 1
            || self.started.elapsed().as_millis() > u128::from(SessionCadence::DURATION_BUDGET_MS)
        {
            self.revoke();
            return Err(KaigiMediaError::Rekey);
        }
        Ok(())
    }

    fn encrypt(
        &mut self,
        plaintext: &[u8],
        send: impl FnOnce(&K) -> &Digest,
    ) -> Result<MediaFrame> {
        if !(1..=KAIGI_MEDIA_MAX_BYTES).contains(&plaintext.len()) {
            return Err(KaigiMediaError::Frame);
        }
        self.charge_payload(plaintext.len())?;
        let Some(sequence) = self.sent.checked_add(1) else {
            self.revoke();
            return Err(KaigiMediaError::Rekey);
        };
        self.sent = sequence;
        let keys = self.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
        let (key, nonce) = self.material(send(keys), sequence)?;
        let ciphertext = crypto::encrypt_chunk(
            &self.suite,
            &key,
            &nonce,
            sequence,
            0,
            &self.channel,
            plaintext,
        )
        .map_err(|_| KaigiMediaError::Authentication)?;
        Ok(MediaFrame {
            sequence,
            ciphertext,
        })
    }

    fn decrypt(&mut self, frame: &MediaFrame, recv: impl FnOnce(&K) -> &Digest) -> Result<Vec<u8>> {
        if !(1..=KAIGI_MEDIA_MAX_BYTES)
            .contains(&frame.ciphertext.len().saturating_sub(AEAD_TAG_BYTES))
        {
            return Err(KaigiMediaError::Frame);
        }
        if frame.sequence <= self.received {
            return Err(KaigiMediaError::Replay);
        }
        let keys = self.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
        let (key, nonce) = self.material(recv(keys), frame.sequence)?;
        let plaintext = crypto::decrypt_chunk(
            &self.suite,
            &key,
            &nonce,
            frame.sequence,
            0,
            &self.channel,
            &frame.ciphertext,
        )
        .map_err(|_| KaigiMediaError::Authentication)?;
        self.charge_payload(plaintext.len())?;
        self.received = frame.sequence;
        Ok(plaintext)
    }

    // Each media frame is a one-chunk segment with a fresh content key.
    fn material(&self, key: &Digest, sequence: u64) -> Result<(Zeroizing<Digest>, Vec<u8>)> {
        let key = crypto::derive_content_key(key, sequence)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let salt = commit(b"nonce", &[&self.channel, &sequence.to_le_bytes()])?;
        let nonce = crypto::derive_chunk_nonce(&salt, 0, &self.suite)
            .map_err(|_| KaigiMediaError::Authentication)?;
        Ok((Zeroizing::new(key), nonce))
    }
}

#[cfg(test)]
mod tests;
