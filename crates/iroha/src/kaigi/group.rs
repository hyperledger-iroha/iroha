//! One encrypted stream per speaker, delivered unchanged to every other member.
//!
//! Start with a fresh publisher-side pairwise handshake to **each** listener.
//! [`KaigiGroupPublisher::start`] consumes those channels and returns one wrapped
//! key per listener. Deliver each update privately to its intended recipient,
//! then fan out each sealed frame unchanged. The listener uses the corresponding
//! viewer channel exactly once in [`KaigiGroupReceiver::accept`].
//!
//! Account signatures certify a fresh per-stream signing key. A listener with
//! the group content key can decrypt frames but cannot sign as the speaker.
//! Use a separate stream for each speaker. Discard old streams on replacement,
//! roster or signer changes, loss of trusted state, or rekey. Keep only one
//! current receiver per speaker. Listeners can still copy received content.

use std::collections::BTreeSet;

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
    roster: &Digest,
    publisher: &PublicKey,
    signing_key: &PublicKey,
    issued_ms: u64,
    key: &Digest,
) -> Result<Digest> {
    commit(
        b"group-stream",
        &[
            roster,
            &encode(publisher)?,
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

impl KaigiMediaSession {
    // An untouched, single-use handshake is required in both directions.
    // Never use the same wrapping key twice or for ordinary pairwise media.
    fn check_for_group(
        &mut self,
        view: KaigiMediaView<'_>,
        publisher: &PublicKey,
        viewer: &PublicKey,
        sending: bool,
    ) -> Result<()> {
        self.epoch.authorize(view)?;
        if self.publisher != sending || self.pair != view.pair(publisher, viewer)? {
            return Err(KaigiMediaError::Membership);
        }
        if self.epoch.sent != 0 || self.epoch.received != 0 {
            return Err(KaigiMediaError::Rekey);
        }
        Ok(())
    }

    fn wrap_nonce(&self) -> Result<Vec<u8>> {
        let seed = commit(b"group-wrap", &[&self.epoch.channel])?;
        crypto::derive_chunk_nonce(&seed, 0, &self.epoch.suite)
            .map_err(|_| KaigiMediaError::Authentication)
    }
}

/// Wrapped sender key for exactly one authenticated listener. Retransmit the
/// original bytes on loss. The recipient is local routing information.
pub struct KaigiGroupDelivery {
    /// Active account key of the intended recipient.
    pub recipient: PublicKey,
    /// Bounded Norito package for this listener's fresh pairwise handshake.
    pub wire: Vec<u8>,
}

/// Single speaker's outgoing group channel. The secret signing key and group
/// content key have the same lifetime and cannot be cloned or persisted.
pub struct KaigiGroupPublisher {
    epoch: MediaEpoch<(Zeroizing<Digest>, KeyPair)>,
}

impl KaigiGroupPublisher {
    /// Distribute a fresh group key to exactly the rest of the roster.
    /// Provide one completed, unused publisher channel for each active signer,
    /// including the host if a participant is speaking. Input order is preserved.
    /// On failure discard the handshakes and establish fresh ones.
    ///
    /// # Errors
    /// Rejects empty, missing, duplicate, extra, switched or stale channels.
    /// No partial distribution is returned on a generation or wrapping failure.
    pub fn start(
        view: KaigiMediaView<'_>,
        publisher: &KeyPair,
        mut channels: Vec<(PublicKey, KaigiMediaSession)>,
    ) -> Result<(Self, Vec<KaigiGroupDelivery>)> {
        view.validate()?;
        if channels.is_empty() || channels.len() != view.roster.signers.len().saturating_sub(1) {
            return Err(KaigiMediaError::Membership);
        }
        let mut pairs = BTreeSet::new();
        for (viewer, session) in &mut channels {
            session.check_for_group(view, publisher.public_key(), viewer, true)?;
            if !pairs.insert(session.pair) {
                return Err(KaigiMediaError::Membership);
            }
        }
        let signing = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let mut key = Zeroizing::new([0; KEY_BYTES]);
        rand::rngs::SysRng
            .try_fill_bytes(&mut *key)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let channel = group_id(
            &view.roster.digest,
            publisher.public_key(),
            signing.public_key(),
            view.ledger_ms,
            &key,
        )?;
        let certificate = Signature::try_new(publisher.private_key(), &channel)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let mut deliveries = Vec::with_capacity(channels.len());
        for (recipient, session) in channels {
            let keys = session.epoch.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
            let wrapped = crypto::wrap_gck(
                &session.epoch.suite,
                &keys[0],
                &session.wrap_nonce()?,
                &key[..],
                FIRST,
                FIRST,
            )
            .map_err(|_| KaigiMediaError::Authentication)?;
            let wire = encode(&KeyPacket {
                update: ContentKeyUpdate {
                    content_key_id: FIRST,
                    valid_from_segment: FIRST,
                    gck_wrapped: wrapped,
                },
                issued_ms: view.ledger_ms,
                signing_key: signing.public_key().clone(),
                certificate: certificate.clone(),
            })?;
            deliveries.push(KaigiGroupDelivery { recipient, wire });
        }
        let epoch = MediaEpoch::new(
            view,
            channel,
            EncryptionSuite::X25519ChaCha20Poly1305(channel),
            (key, signing),
        );
        Ok((Self { epoch }, deliveries))
    }

    /// Seal one frame. Send the exact returned bytes to every listener.
    ///
    /// # Errors
    /// Rejects stale membership, expired or exhausted epochs, invalid lengths
    /// and encryption or signing failures.
    pub fn seal(&mut self, view: KaigiMediaView<'_>, plaintext: &[u8]) -> Result<Vec<u8>> {
        self.epoch.authorize(view)?;
        let frame = self.epoch.encrypt(plaintext, |keys| &keys.0)?;
        let (_, signing) = self.epoch.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
        let signature = Signature::try_new(
            signing.private_key(),
            &signed_digest(&self.epoch.channel, &frame)?,
        )
        .map_err(|_| KaigiMediaError::Authentication)?;
        encode(&SignedFrame { frame, signature })
    }

    /// Permanently discard this speaker's signing key and content key.
    pub fn revoke(&mut self) {
        self.epoch.revoke();
    }
}

/// A listener's authenticated, replay-protected stream from a single speaker.
pub struct KaigiGroupReceiver {
    epoch: MediaEpoch<Zeroizing<Digest>>,
    signing_key: PublicKey,
}

impl KaigiGroupReceiver {
    /// Install a key package delivered to the listener via its viewer channel.
    /// Success irrevocably consumes the pairwise keys. An invalid packet cannot
    /// consume a valid handshake or rewind a receiver's sequence.
    ///
    /// # Errors
    /// Rejects stale views, mismatched identities, forged or replayed packages,
    /// used pairwise sessions and invalid or expired sender certificates.
    pub fn accept(
        view: KaigiMediaView<'_>,
        publisher: &PublicKey,
        viewer: &PublicKey,
        session: &mut KaigiMediaSession,
        wire: &[u8],
    ) -> Result<Self> {
        session.check_for_group(view, publisher, viewer, false)?;
        if wire.len() > MAX_WIRE_BYTES {
            return Err(KaigiMediaError::Frame);
        }
        let packet: KeyPacket =
            norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
                .map_err(|_| KaigiMediaError::Frame)?;
        let wrapped = &packet.update.gck_wrapped;
        if packet.update.content_key_id != FIRST
            || packet.update.valid_from_segment != FIRST
            || packet.signing_key.algorithm() != Algorithm::Ed25519
            || packet.issued_ms < view.roster.created_at_ms
            || packet.issued_ms > view.ledger_ms
            || view.ledger_ms - packet.issued_ms > SessionCadence::DURATION_BUDGET_MS
            || wrapped.len() != NONCE_BYTES + KEY_BYTES + AEAD_TAG_BYTES
            || !wrapped.starts_with(&session.wrap_nonce()?)
        {
            return Err(KaigiMediaError::Authentication);
        }
        let keys = session.epoch.keys.as_ref().ok_or(KaigiMediaError::Rekey)?;
        let (nonce, ciphertext) = wrapped.split_at(NONCE_BYTES);
        let raw = Zeroizing::new(
            crypto::unwrap_gck(
                &session.epoch.suite,
                &keys[1],
                nonce,
                ciphertext,
                FIRST,
                FIRST,
            )
            .map_err(|_| KaigiMediaError::Authentication)?,
        );
        let key = Zeroizing::new(
            Digest::try_from(&raw[..]).map_err(|_| KaigiMediaError::Authentication)?,
        );
        let channel = group_id(
            &view.roster.digest,
            publisher,
            &packet.signing_key,
            packet.issued_ms,
            &key,
        )?;
        packet
            .certificate
            .verify(publisher, &channel)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let mut epoch = MediaEpoch::new(
            view,
            channel,
            EncryptionSuite::X25519ChaCha20Poly1305(channel),
            key,
        );
        epoch.cadence = SessionCadence::new(packet.issued_ms);
        epoch.started = session.epoch.started;
        session.revoke();
        Ok(Self {
            epoch,
            signing_key: packet.signing_key,
        })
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

    /// Permanently discard this listener's copy of the group key.
    pub fn revoke(&mut self) {
        self.epoch.revoke();
    }
}

#[cfg(test)]
mod tests;
