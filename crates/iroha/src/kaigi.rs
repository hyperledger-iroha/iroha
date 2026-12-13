//! Pairwise and group encrypted Kaigi media over an application-supplied transport.
//!
//! Both endpoints must independently authenticate the latest committed roster,
//! signer lineages and membership epoch before a handshake and throughout the
//! call. Never take these inputs from a peer. A public call summary alone is
//! insufficient. Drop sessions whenever trusted state becomes unavailable.
//! On keyed State networks, [`certified::CertifiedKaigiMediaRoster`] checks
//! private rosters with original single-key signers against certified rows.
//!
//! The account key (including ML-DSA) certifies a one-use Ed25519 streaming
//! update. Streaming derives directional keys from ephemeral X25519. This gives
//! classical confidentiality, even with post-quantum account signatures.
//! A new handshake is mandatory after any membership or signing-key change.
//! Media frames and session secrets stay off the ledger. The ledger exposes
//! original participant account IDs in either proof mode.

pub mod certified;
pub mod group;
pub mod receipt;

use std::{collections::BTreeMap, num::NonZeroU64, sync::Arc};

use iroha_crypto::{
    Algorithm, KeyPair, PublicKey, Signature,
    native_commitment::{NativeCommitmentDomainV1, NativeCommitmentFrameV1},
    streaming::{SessionCadence, StreamingSession},
};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    kaigi::{
        KAIGI_MAX_PARTICIPANTS_V1, KaigiPrivacyMode, KaigiRecord, KaigiStatus,
        authorization::{KaigiAuthorizationIdentitiesV1, kaigi_account_identity_v1},
    },
};
use norito::{
    derive::{Decode, Encode},
    streaming::{CapabilityRole, EncryptionSuite, KeyUpdate, crypto},
};
use zeroize::Zeroizing;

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
    /// A party is absent, a signer is ambiguous, or the roster is inconsistent.
    #[error("unresolved Kaigi membership")]
    Membership,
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
    /// A usage interval or previous meter is inconsistent with committed state.
    #[error("invalid Kaigi usage interval")]
    Usage,
    /// The cumulative amount exceeds a local spending limit.
    #[error("Kaigi usage budget exceeded")]
    Budget,
    /// A Norito frame is malformed or exceeds the media bounds.
    #[error("invalid Kaigi media frame")]
    Frame,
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

fn identity(account: &AccountId) -> Result<Digest> {
    kaigi_account_identity_v1(account)
        .map(|id| id.into_bytes())
        .map_err(|_| KaigiMediaError::Membership)
}

/// Cached binding of one authenticated membership snapshot. Rebuild this
/// snapshot whenever the roster, account lineages, or call status changes.
pub struct KaigiMediaRoster {
    digest: Digest,
    // Local to one uninterrupted series of certified reads. Never transmitted
    // or mixed into the digest shared by independent endpoints.
    continuity: Option<Arc<()>>,
    host_signer: AccountId,
    meter: receipt::Meter,
    signers: BTreeMap<AccountId, Digest>,
    created_at_ms: u64,
    expires_at_ms: u64,
    live: bool,
}

impl KaigiMediaRoster {
    /// Derive a private call's membership epoch from its committed participation history.
    ///
    /// Each completed seat counts one join and one departure, including host
    /// evictions. Each currently occupied seat contributes its last join.
    /// Invitations, billing updates and unrelated blocks leave the epoch intact.
    /// Resolve each original owner to its trusted current account as for
    /// [`Self::from_committed`]. Never supply an unverified record or resolver.
    ///
    /// # Errors
    /// Rejects transparent calls (which do not retain seat history), impossible
    /// counters, inconsistent rosters and unresolved or ambiguous signers.
    pub fn from_private_record(
        network: NetworkId,
        call: &KaigiRecord,
        resolve: impl FnMut(&AccountId) -> Option<AccountId>,
    ) -> Result<Self> {
        if call.privacy_mode != KaigiPrivacyMode::ZkRosterV1 {
            return Err(KaigiMediaError::Membership);
        }
        let epoch = call
            .private_participation
            .entries()
            .iter()
            .try_fold(1_u64, |count, seat| {
                let completed = seat.sequence().checked_sub(1)?.checked_mul(2)?;
                count
                    .checked_add(completed)?
                    .checked_add(u64::from(seat.active_commitment().is_some()))
            })
            .and_then(NonZeroU64::new)
            .ok_or(KaigiMediaError::Membership)?;
        Self::from_committed(network, call, epoch, resolve)
    }

    /// Bind a verified ledger record and its current signing accounts.
    ///
    /// Prefer [`Self::from_private_record`] for private calls. Otherwise
    /// supply the same trusted, strictly increasing membership change counter
    /// on all peers, including after leave/rejoin with an unchanged final set.
    /// The resolver must return the unique active account for each original
    /// owner, or `None` on uncertainty. Neither source is verified by the SDK.
    ///
    /// # Errors
    /// Rejects inconsistent rosters, missing or colliding lineages and accounts
    /// that cannot be authenticated with a single public key.
    pub fn from_committed(
        network: NetworkId,
        call: &KaigiRecord,
        epoch: NonZeroU64,
        mut resolve: impl FnMut(&AccountId) -> Option<AccountId>,
    ) -> Result<Self> {
        let private = call.privacy_mode == KaigiPrivacyMode::ZkRosterV1;
        let entries = call.private_participation.entries();
        let limit = call
            .max_participants
            .map_or(KAIGI_MAX_PARTICIPANTS_V1, |n| n as usize);
        if !(1..=KAIGI_MAX_PARTICIPANTS_V1).contains(&limit)
            || call.participants.len() > limit
            || call.roster_commitments.len() > limit
            || call
                .host_commitment
                .as_ref()
                .is_some_and(|host| call.roster_commitments.contains(host))
            || call.participants.windows(2).any(|pair| pair[0] >= pair[1])
            || call.host_commitment.is_some() != private
            || (private && !call.participants.is_empty())
            || (!private && !entries.is_empty())
            || call.roster_root != KaigiRecord::compute_roster_root(&call.roster_commitments)
        {
            return Err(KaigiMediaError::Membership);
        }
        let commitments = call
            .roster_commitments
            .iter()
            .map(|c| c.commitment)
            .collect::<Vec<_>>();
        call.private_participation
            .validate_against_roster(&commitments)
            .map_err(|_| KaigiMediaError::Membership)?;
        let ids = KaigiAuthorizationIdentitiesV1::new(network, &call.id, &call.host, &call.host)
            .map_err(|_| KaigiMediaError::Membership)?;
        let mut signers = BTreeMap::new();
        let mut bindings = Vec::new();
        let mut bind = |owner: &AccountId| -> Result<AccountId> {
            let signer = resolve(owner).ok_or(KaigiMediaError::Membership)?;
            signer
                .single_key_algorithm()
                .map_err(|_| KaigiMediaError::Membership)?;
            let signer_id = identity(&signer)?;
            if signers.insert(signer.clone(), signer_id).is_some() {
                return Err(KaigiMediaError::Membership);
            }
            bindings.extend_from_slice(&identity(owner)?);
            bindings.extend_from_slice(&signer_id);
            Ok(signer)
        };
        let host_signer = bind(&call.host)?;
        for owner in &call.participants {
            if owner == &call.host {
                return Err(KaigiMediaError::Membership);
            }
            bind(owner)?;
        }
        for entry in entries {
            if entry.original_account() == &call.host {
                return Err(KaigiMediaError::Membership);
            }
            if entry.active_commitment().is_some() {
                bind(entry.original_account())?;
            }
        }
        let digest = commit(
            b"roster",
            &[
                network.as_bytes(),
                ids.call_id.as_bytes(),
                ids.host_id.as_bytes(),
                &call.created_at_ms.to_le_bytes(),
                &epoch.get().to_le_bytes(),
                &[u8::from(private)],
                call.roster_root.as_ref(),
                &norito::encode_canonical(
                    &call
                        .host_commitment
                        .map(|value| value.commitment.to_le_bytes()),
                )
                .map_err(|_| KaigiMediaError::Frame)?,
                &norito::encode_canonical(&call.private_participation)
                    .map_err(|_| KaigiMediaError::Frame)?,
                &bindings,
            ],
        )?;
        Ok(Self {
            digest,
            continuity: None,
            host_signer,
            meter: receipt::Meter::from(call),
            signers,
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

/// Trusted authorization input for each handshake step and media frame.
#[derive(Clone, Copy)]
pub struct KaigiMediaView<'a> {
    roster: &'a KaigiMediaRoster,
    ledger_ms: u64,
}

impl<'a> KaigiMediaView<'a> {
    /// Active signing accounts, including the host. The handshake checks the
    /// supplied public keys against these commitments before verifying signatures.
    pub fn signers(self) -> impl ExactSizeIterator<Item = &'a AccountId> {
        self.roster.signers.keys()
    }

    /// Current signing account of the host. To authenticate a host-specific
    /// operation, check the supplied key with [`AccountId::bind_signer_key`].
    #[must_use]
    pub fn host_signer(self) -> &'a AccountId {
        &self.roster.host_signer
    }

    fn validate(self) -> Result<()> {
        if !self.roster.live
            || !(self.roster.created_at_ms..self.roster.expires_at_ms).contains(&self.ledger_ms)
        {
            return Err(KaigiMediaError::Inactive);
        }
        Ok(())
    }

    fn pair(self, publisher: &PublicKey, viewer: &PublicKey) -> Result<Digest> {
        self.validate()?;
        self.account_pair(
            &AccountId::new(publisher.clone()),
            &AccountId::new(viewer.clone()),
        )
    }

    fn account_pair(self, publisher: &AccountId, viewer: &AccountId) -> Result<Digest> {
        let signers = &self.roster.signers;
        let (Some(sender), Some(receiver)) = (signers.get(publisher), signers.get(viewer)) else {
            return Err(KaigiMediaError::Membership);
        };
        if sender == receiver {
            return Err(KaigiMediaError::Membership);
        }
        commit(b"ordered-peers", &[&self.roster.digest, sender, receiver])
    }
}

// A proof gap must break a channel even when the next certified roster
// contains exactly the same accounts. Pointer identity is process-local.
struct MediaBinding {
    digest: Digest,
    continuity: Option<Arc<()>>,
}

impl MediaBinding {
    fn new(view: KaigiMediaView<'_>) -> Self {
        Self {
            digest: view.roster.digest,
            continuity: view.roster.continuity.clone(),
        }
    }

    fn check(&self, view: KaigiMediaView<'_>) -> Result<()> {
        view.validate()?;
        let continuous = match (&self.continuity, &view.roster.continuity) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if !continuous || self.digest != view.roster.digest {
            return Err(KaigiMediaError::Rekey);
        }
        Ok(())
    }
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::SignedUpdateV1")]
struct SignedUpdate {
    update: KeyUpdate,
    signing_key: PublicKey,
    signature: Signature,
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

    fn certificate(key: &PublicKey, update: &KeyUpdate) -> Result<Digest> {
        commit(b"account-update", &[&encode(key)?, &encode(update)?])
    }

    fn issue(
        stream: &mut StreamingSession,
        signer: &KeyPair,
        id: Digest,
        counter: u64,
    ) -> Result<Self> {
        let ephemeral = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let update = stream
            .build_key_update(
                id,
                &EncryptionSuite::X25519ChaCha20Poly1305(id),
                1,
                counter,
                ephemeral.private_key(),
            )
            .map_err(|_| KaigiMediaError::Authentication)?;
        let signing_key = ephemeral.public_key().clone();
        let signature = Signature::try_new(
            signer.private_key(),
            &Self::certificate(&signing_key, &update)?,
        )
        .map_err(|_| KaigiMediaError::Authentication)?;
        Ok(Self {
            update,
            signing_key,
            signature,
        })
    }

    fn verify(
        &self,
        stream: &mut StreamingSession,
        signer: &PublicKey,
        id: Digest,
        counter: u64,
    ) -> Result<()> {
        if self.update.protocol_version != 1
            || self.update.key_counter != counter
            || self.update.session_id != id
            || self.update.pub_ephemeral.len() != 32
            || self.update.suite != EncryptionSuite::X25519ChaCha20Poly1305(id)
        {
            return Err(KaigiMediaError::Authentication);
        }
        self.signature
            .verify(signer, &Self::certificate(&self.signing_key, &self.update)?)
            .map_err(|_| KaigiMediaError::Authentication)?;
        stream
            .process_remote_key_update(&self.update, &self.signing_key)
            .map_err(|_| KaigiMediaError::Authentication)?;
        Ok(())
    }
}

/// A single-use publisher handshake. Dropping it discards the ephemeral key.
pub struct KaigiMediaOffer {
    pair: Digest,
    stream: StreamingSession,
    binding: MediaBinding,
    ledger_ms: u64,
    id: Digest,
    viewer: PublicKey,
}

impl KaigiMediaOffer {
    /// Start a fresh bidirectional channel and return the offer bytes to send.
    ///
    /// # Errors
    /// Rejects inactive calls, invalid parties, and key generation or signing failures.
    pub fn start(
        view: KaigiMediaView<'_>,
        publisher: &KeyPair,
        viewer: &PublicKey,
    ) -> Result<(Self, Vec<u8>)> {
        let pair = view.pair(publisher.public_key(), viewer)?;
        let mut stream = StreamingSession::new(CapabilityRole::Publisher);
        // Only the mechanism matters for generation. Use the resulting fresh
        // offer ID as the wire fingerprint to avoid a stable peer-pair tag.
        let public = stream
            .local_ephemeral_public(&EncryptionSuite::X25519ChaCha20Poly1305([0; 32]))
            .map_err(|_| KaigiMediaError::Authentication)?;
        let id = commit(b"offer", &[&pair, &public])?;
        let wire = encode(&SignedUpdate::issue(&mut stream, publisher, id, 1)?)?;
        Ok((
            Self {
                stream,
                pair,
                binding: MediaBinding::new(view),
                ledger_ms: view.ledger_ms,
                id,
                viewer: viewer.clone(),
            },
            wire,
        ))
    }

    /// Consume the outstanding offer and verify the intended viewer's response.
    ///
    /// # Errors
    /// Rejects stale membership, altered answers and answers for another offer.
    pub fn finish(mut self, view: KaigiMediaView<'_>, answer: &[u8]) -> Result<KaigiMediaSession> {
        self.binding.check(view)?;
        if view.ledger_ms < self.ledger_ms {
            return Err(KaigiMediaError::Rekey);
        }
        let answer = SignedUpdate::decode(answer)?;
        answer.verify(&mut self.stream, &self.viewer, self.id, 2)?;
        KaigiMediaSession::establish(&self.stream, view, &answer.update, self.pair)
    }
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::MediaFrameV1")]
struct MediaFrame {
    sequence: u64,
    ciphertext: Vec<u8>,
}

/// Bidirectional, in-memory channel for two authenticated Kaigi participants.
/// Sequence numbers and transport keys cannot be cloned or restored.
pub struct KaigiMediaSession {
    pair: Digest,
    receipts: receipt::Progress,
    publisher: bool,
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
        viewer: &KeyPair,
        publisher: &PublicKey,
        wire: &[u8],
    ) -> Result<(Self, Vec<u8>)> {
        let pair = view.pair(publisher, viewer.public_key())?;
        let offer = SignedUpdate::decode(wire)?;
        let id = commit(b"offer", &[&pair, &offer.update.pub_ephemeral])?;
        let mut stream = StreamingSession::new(CapabilityRole::Viewer);
        stream
            .local_ephemeral_public(&EncryptionSuite::X25519ChaCha20Poly1305(id))
            .map_err(|_| KaigiMediaError::Authentication)?;
        offer.verify(&mut stream, publisher, id, 1)?;
        let answer = SignedUpdate::issue(&mut stream, viewer, id, 2)?;
        let session = Self::establish(&stream, view, &answer.update, pair)?;
        Ok((session, encode(&answer)?))
    }

    fn establish(
        stream: &StreamingSession,
        view: KaigiMediaView<'_>,
        answer: &KeyUpdate,
        pair: Digest,
    ) -> Result<Self> {
        let keys = stream
            .transport_keys()
            .ok_or(KaigiMediaError::Authentication)?;
        let channel = commit(b"channel", &[&answer.session_id, &answer.pub_ephemeral])?;
        Ok(Self {
            pair,
            receipts: receipt::Progress::default(),
            publisher: stream.role() == CapabilityRole::Publisher,
            epoch: MediaEpoch::new(
                view,
                channel,
                answer.suite,
                Zeroizing::new([keys.send, keys.recv]),
            ),
        })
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
        if !self.publisher && self.epoch.received == 0 {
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
