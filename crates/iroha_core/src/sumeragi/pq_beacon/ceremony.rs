//! Per-seat preparation and private row custody for a single native beacon round.
//!
//! A node keeps its original ML-KEM key independently of all public frames.
//! A dealer must retain the original encrypted deliveries for retransmission.
//! Recipients sign only after verifying the row and recording durable custody.
//! Only an authenticated native freeze permits the private row to leave custody.

pub mod storage;

use std::io;

use iroha_crypto::{Algorithm, KeyPair, ML_DSA_65_SIGNATURE_BYTES, Signature};
use iroha_data_model::sumeragi_finality::pq_beacon::{
    BeaconError, CommitmentV1, FrozenV1, ReceiptV1, RoundV1, RowV1, Word,
};
use soranet_pq::{MlKemKeyPair, MlKemSuite};
use zeroize::Zeroizing;

use super::transport;
pub use super::transport::{TransportError, generate_keypair};

const KEM: MlKemSuite = MlKemSuite::MlKem768;

/// Upper limit for one canonical signed recipient registration.
pub const MAX_RECIPIENT_BYTES: usize = 8 * 1024;
/// Upper limit for a signed registration, full dealer table, signature and encrypted row.
pub const MAX_DELIVERY_BYTES: usize = 64 * 1024;

/// Failure to prepare, verify, retain or release a private contribution.
#[derive(Debug, thiserror::Error)]
#[allow(
    variant_size_differences,
    reason = "Retain the original small I/O error inline"
)]
pub enum CeremonyError {
    /// The authenticated round rejected an identity, commitment or proof.
    #[error(transparent)]
    Beacon(#[from] BeaconError),
    /// The original ML-KEM key is missing, malformed or inconsistent with the registration.
    #[error("invalid PQ beacon recipient key")]
    RecipientKey,
    /// A dealer could not obtain fresh randomness.
    #[error("PQ beacon dealer entropy unavailable")]
    Entropy,
    /// The exact incumbent could not sign the requested role.
    #[error("PQ beacon ML-DSA signing failed")]
    Signing,
    /// The protected row transport refused the operation.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// Local durable storage failed before receipt signing.
    #[error("PQ beacon row retention failed")]
    Retention(#[source] io::Error),
}

/// One authenticated encryption key for an incumbent seat and slot.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconRecipientV1")]
#[norito(deny_unknown_fields)]
pub struct RecipientV1 {
    /// Zero-based incumbent seat.
    pub seat: u8,
    /// The public ML-KEM-768 key identifies the independently retained secret key.
    pub public_key: Vec<u8>,
    /// ML-DSA-65 authentication over the round's recipient challenge.
    pub signature: Vec<u8>,
}

/// Public, replayable delivery addressed to one independently registered recipient.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconDeliveryV1")]
#[norito(deny_unknown_fields)]
pub struct DeliveryV1 {
    /// The originating slot must match the locally authenticated round.
    pub slot: Word,
    /// The complete public table shared by the dealer's recipients.
    pub commitment: CommitmentV1,
    /// Dealer ML-DSA-65 authorization over that exact table and slot.
    pub signature: Vec<u8>,
    /// Signed recipient key and durable key identifier.
    pub recipient: RecipientV1,
    /// Fixed-size ML-KEM-768 capsule and authenticated encrypted row.
    pub envelope: Vec<u8>,
}

fn frame_limits(bytes: &[u8], maximum: usize) -> Result<norito::DecodeLimits, BeaconError> {
    if bytes.is_empty() || bytes.len() > maximum {
        return Err(BeaconError::Frame);
    }
    Ok(norito::DecodeLimits::new(
        ML_DSA_65_SIGNATURE_BYTES,
        bytes.len(),
        bytes.len() * 4,
        bytes.len() * 8 + 64 * 1024,
        16,
    ))
}

impl RecipientV1 {
    /// Decode a bounded canonical registration. The dealer verifies the signature in [`deal`].
    ///
    /// # Errors
    /// Rejects oversized, malformed or noncanonical frames.
    pub fn decode(bytes: &[u8]) -> Result<Self, BeaconError> {
        norito::decode_canonical_with_limits(bytes, frame_limits(bytes, MAX_RECIPIENT_BYTES)?)
            .map_err(|_| BeaconError::Frame)
    }

    pub(super) fn verify(&self, round: &RoundV1) -> Result<(), CeremonyError> {
        KEM.validate_public_key(&self.public_key)
            .map_err(|_| CeremonyError::RecipientKey)?;
        let message = round.recipient_message(self.seat, &self.public_key)?;
        round.verify_signature(self.seat, &message, &self.signature)?;
        Ok(())
    }
}

impl DeliveryV1 {
    /// Decode an original bounded canonical envelope for [`receive`] or [`restore`].
    ///
    /// # Errors
    /// Rejects oversized, malformed or noncanonical frames.
    pub fn decode(bytes: &[u8]) -> Result<Self, BeaconError> {
        norito::decode_canonical_with_limits(bytes, frame_limits(bytes, MAX_DELIVERY_BYTES)?)
            .map_err(|_| BeaconError::Frame)
    }
}

fn seat(round: &RoundV1, signer: &KeyPair) -> Result<u8, BeaconError> {
    let public = signer.public_key();
    if public.try_algorithm() != Ok(Algorithm::MlDsa) {
        return Err(BeaconError::Authority);
    }
    round
        .keys()
        .iter()
        .position(|key| key == public)
        .and_then(|index| u8::try_from(index).ok())
        .ok_or(BeaconError::Authority)
}

fn sign(
    round: &RoundV1,
    signer: &KeyPair,
    index: u8,
    message: &Word,
) -> Result<Vec<u8>, CeremonyError> {
    let signature =
        Signature::try_new(signer.private_key(), message).map_err(|_| CeremonyError::Signing)?;
    round.verify_signature(index, message, signature.payload())?;
    Ok(signature.payload().to_vec())
}

/// Register the exact public half of a locally retained ML-KEM-768 key pair.
/// Each honest recipient keeps a separate private key. Signing a registration
/// authenticates that seat's choice, without proving exclusive key ownership.
///
/// # Errors
/// Rejects a foreign signing identity, malformed key pair or failed signature.
pub fn register(
    round: &RoundV1,
    signer: &KeyPair,
    keys: &MlKemKeyPair,
) -> Result<RecipientV1, CeremonyError> {
    let seat = seat(round, signer)?;
    KEM.validate_key_pair(keys.public_key(), keys.secret_key())
        .map_err(|_| CeremonyError::RecipientKey)?;
    let message = round.recipient_message(seat, keys.public_key())?;
    Ok(RecipientV1 {
        seat,
        public_key: keys.public_key().to_vec(),
        signature: sign(round, signer, seat, &message)?,
    })
}

/// Prepare one fresh contribution and encrypt the requested rows in caller order.
///
/// Authenticate all supplied registrations before sampling. A subset may be
/// smaller than the receipt quorum. The public freeze verifier enforces quorum.
/// Persist the original deliveries before first publication and reuse them on retry.
/// Use [`storage::deal`] for durable retries and late registrations.
///
/// # Errors
/// Refuses an empty set, repeated seats, foreign registrations and local production failures.
pub fn deal(
    round: &RoundV1,
    signer: &KeyPair,
    recipients: &[RecipientV1],
) -> Result<Vec<DeliveryV1>, CeremonyError> {
    let dealer = seat(round, signer)?;
    verify_recipients(round, recipients)?;
    let (commitment, rows) = fresh_contribution(round, dealer)?;
    let signature = sign(round, signer, dealer, &round.deal_message(&commitment)?)?;
    recipients
        .iter()
        .map(|recipient| {
            let row = rows
                .get(usize::from(recipient.seat))
                .ok_or(BeaconError::Shape)?;
            seal_delivery(round, &commitment, &signature, recipient, row)
        })
        .collect()
}

fn verify_recipients(round: &RoundV1, recipients: &[RecipientV1]) -> Result<(), CeremonyError> {
    if recipients.is_empty() || recipients.len() > round.keys().len() {
        return Err(BeaconError::Shape.into());
    }
    for (index, recipient) in recipients.iter().enumerate() {
        recipient.verify(round)?;
        // A faulty seat can sign a copy of someone else's public key, but it
        // cannot reserve the owner's seat by doing so. The envelope binding
        // and the signed receipt both name the exact recipient seat.
        if recipients[..index]
            .iter()
            .any(|prior| prior.seat == recipient.seat)
        {
            return Err(BeaconError::Shape.into());
        }
    }
    Ok(())
}

fn fresh_contribution(
    round: &RoundV1,
    dealer: u8,
) -> Result<(CommitmentV1, Vec<RowV1>), CeremonyError> {
    let mut entropy = Zeroizing::new(vec![[0_u8; 48]; round.entropy_words()]);
    rand::TryRng::try_fill_bytes(&mut rand::rngs::SysRng, entropy.as_flattened_mut())
        .map_err(|_| CeremonyError::Entropy)?;
    if entropy.as_flattened().iter().all(|&byte| byte == 0) {
        return Err(CeremonyError::Entropy);
    }
    Ok(round.distribute(dealer, &entropy)?)
}

fn seal_delivery(
    round: &RoundV1,
    commitment: &CommitmentV1,
    signature: &[u8],
    recipient: &RecipientV1,
    row: &RowV1,
) -> Result<DeliveryV1, CeremonyError> {
    if row.seat != recipient.seat {
        return Err(BeaconError::Shape.into());
    }
    let binding = round.delivery_binding(commitment, recipient.seat, &recipient.public_key)?;
    Ok(DeliveryV1 {
        slot: *round.slot(),
        commitment: commitment.clone(),
        signature: signature.to_vec(),
        recipient: recipient.clone(),
        envelope: transport::seal(&recipient.public_key, &binding, row)?,
    })
}

/// A checked private row that can be released only for its exact certified freeze.
/// This owner provides no plaintext accessor, cloning, debugging or wire encoding.
pub struct CustodyV1 {
    slot: Word,
    table: CommitmentV1,
    row: RowV1,
}

impl CustodyV1 {
    /// Consume custody to open this recipient's acknowledged row for its frozen dealer.
    ///
    /// # Errors
    /// Rejects a different round, omitted receipt or mismatched commitment.
    pub fn release(self, frozen: &FrozenV1) -> Result<RowV1, CeremonyError> {
        if &self.slot != frozen.slot() {
            return Err(BeaconError::Authority.into());
        }
        frozen.check_custody(&self.table, &self.row)?;
        Ok(self.row)
    }
}

fn checked_custody(
    round: &RoundV1,
    signer: &KeyPair,
    keys: &MlKemKeyPair,
    delivery: &DeliveryV1,
) -> Result<(CustodyV1, Word), CeremonyError> {
    let recipient = &delivery.recipient;
    if &delivery.slot != round.slot() || seat(round, signer)? != recipient.seat {
        return Err(BeaconError::Authority.into());
    }
    if delivery.envelope.len() != transport::ENVELOPE_BYTES {
        return Err(BeaconError::Frame.into());
    }
    if recipient.public_key.as_slice() != keys.public_key() {
        return Err(CeremonyError::RecipientKey);
    }
    recipient.verify(round)?;
    round.verify_dealer(&delivery.commitment, &delivery.signature)?;
    KEM.validate_key_pair(keys.public_key(), keys.secret_key())
        .map_err(|_| CeremonyError::RecipientKey)?;
    let binding =
        round.delivery_binding(&delivery.commitment, recipient.seat, keys.public_key())?;
    let row = transport::open(keys.secret_key(), &binding, &delivery.envelope)?;
    if row.seat != recipient.seat {
        return Err(BeaconError::Authority.into());
    }
    // The public challenge constructor checks every intersection before retention.
    let challenge = round.receipt_message(&delivery.commitment, &row)?;
    let custody = CustodyV1 {
        slot: *round.slot(),
        table: delivery.commitment.clone(),
        row,
    };
    Ok((custody, challenge))
}

/// Verify the original delivery, durably retain it, then sign its custody receipt.
///
/// The callback must commit this exact delivery and its recipient public key as
/// the handle of the independently retained secret key before returning success.
/// It must accept an identical retry and reject a conflicting record for the
/// same slot, dealer and recipient. No signing occurs if the callback fails.
///
/// # Errors
/// Propagates invalid delivery, retention or signing failures. Retry with the
/// same delivery and keys, including after interrupted publication.
pub fn receive(
    round: &RoundV1,
    signer: &KeyPair,
    keys: &MlKemKeyPair,
    delivery: &DeliveryV1,
    retain: impl FnOnce(&DeliveryV1) -> io::Result<()>,
) -> Result<(CustodyV1, ReceiptV1), CeremonyError> {
    let (custody, challenge) = checked_custody(round, signer, keys, delivery)?;
    retain(delivery).map_err(CeremonyError::Retention)?;
    let receipt = ReceiptV1 {
        seat: delivery.recipient.seat,
        signature: sign(round, signer, delivery.recipient.seat, &challenge)?,
    };
    Ok((custody, receipt))
}

/// Restore custody from an independently retained key and the original encrypted
/// delivery. The complete verification repeats without issuing another receipt.
///
/// # Errors
/// Rejects foreign slots, identities, keys, signatures, envelopes or cross points.
pub fn restore(
    round: &RoundV1,
    signer: &KeyPair,
    keys: &MlKemKeyPair,
    delivery: &DeliveryV1,
) -> Result<CustodyV1, CeremonyError> {
    checked_custody(round, signer, keys, delivery).map(|(custody, _)| custody)
}

#[cfg(test)]
mod tests;
