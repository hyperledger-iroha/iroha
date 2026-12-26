//! Create-only storage for original PQ beacon deliveries.
//!
//! Use the same private directory across restarts. A record contains public
//! commitments, registrations, signatures and ciphertext only. Keep the original
//! dealer and recipient ML-KEM keys in separate custody. Losing the storage root or rolling it
//! back requires independent recovery before the validator may participate.

use std::{fs::File, io};

use iroha_crypto::KeyPair;
use iroha_data_model::{
    sumeragi::epoch::MAX_VALIDATORS,
    sumeragi_finality::pq_beacon::{CommitmentV1, ReceiptV1, RoundV1, Word},
};
use iroha_fs::{CustodyEntryKind, PrivateDirectory, PublishMode};
use sha2::{Digest as _, Sha384};
use soranet_pq::MlKemKeyPair;
use zeroize::Zeroizing;

use super::{CeremonyError, CustodyV1, DeliveryV1, MAX_DELIVERY_BYTES, RecipientV1, transport};

const MAX_SENT_BYTES: usize = MAX_DELIVERY_BYTES + 8192;
const MAX_VAULT_BYTES: usize = MAX_SENT_BYTES + MAX_VALIDATORS * (transport::ENVELOPE_BYTES + 32);
const PIN_BYTES: usize = 48;

/// A storage refusal never authorizes replacing an earlier record.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// The exact local operation failed before disclosure.
    #[error(transparent)]
    Ceremony(#[from] CeremonyError),
    /// Directory custody, writer exclusion or durability could not be established.
    #[error("PQ beacon storage unavailable")]
    Io(#[from] io::Error),
    /// The immutable record belongs to different inputs.
    #[error("conflicting PQ beacon custody record")]
    Conflict,
    /// The retained encrypted set is damaged or unauthenticated.
    #[error("invalid PQ beacon custody record")]
    Invalid,
    /// The round finished and its private records were retired. It never opens again.
    #[error("retired PQ beacon round")]
    Retired,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid PQ beacon storage record",
    )
}

fn pin_digest(bytes: &[u8]) -> Word {
    Sha384::digest(bytes).into()
}

fn name(round: &RoundV1, dealer: u8, recipient: Option<u8>) -> String {
    record_name(&hex::encode(round.slot()), dealer, recipient)
}

fn record_name(slot: &str, dealer: u8, recipient: Option<u8>) -> String {
    match recipient {
        None => format!("deal-{slot}-{dealer:02}"),
        Some(seat) => format!("row-{slot}-{dealer:02}-{seat:02}"),
    }
}

fn sent_name(round: &RoundV1, dealer: u8, seat: u8) -> String {
    sent_record_name(&hex::encode(round.slot()), dealer, seat)
}

fn sent_record_name(slot: &str, dealer: u8, seat: u8) -> String {
    format!("sent-{slot}-{dealer:02}-{seat:02}")
}

fn role_name(slot: &str, seat: u8, role: &str) -> String {
    format!("{role}-{slot}-{seat:02}")
}

/// Leaf of one seat's signed registration, stored beside its deliveries.
pub(in crate::sumeragi::pq_beacon) fn registration_name(slot: &Word, seat: u8) -> String {
    format!(
        "{}.norito",
        role_name(&hex::encode(slot), seat, "recipient")
    )
}

// Separate records can progress independently. The immutable pin distinguishes
// an absent first publication from a lost original after a successful return.
struct Record<'a> {
    directory: &'a PrivateDirectory,
    leaf: String,
    pin: String,
    lock_name: String,
    lock: File,
    limit: usize,
}

impl<'a> Record<'a> {
    fn acquire(
        directory: &'a PrivateDirectory,
        stem: &str,
        limit: usize,
        existing: bool,
    ) -> io::Result<Self> {
        let lock_name = format!("{stem}.lock");
        let lock = if existing {
            directory.open_existing_lock(&lock_name)?
        } else {
            directory.open_lock(&lock_name)?
        };
        lock.try_lock().map_err(io::Error::from)?;
        directory.require_same_lock(&lock_name, &lock)?;
        Ok(Self {
            directory,
            leaf: format!("{stem}.norito"),
            pin: format!("{stem}.sha384"),
            lock_name,
            lock,
            limit,
        })
    }

    fn read(&self, require_pin: bool) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let bytes = self.directory.read_optional(&self.leaf, self.limit)?;
        match self.directory.read_optional(&self.pin, PIN_BYTES)? {
            Some(pin) => {
                let original = bytes.as_deref().ok_or_else(invalid)?;
                if pin.as_slice() != pin_digest(original).as_slice() {
                    return Err(invalid());
                }
            }
            None if require_pin => return Err(invalid()),
            None => {}
        }
        self.directory
            .require_same_lock(&self.lock_name, &self.lock)?;
        Ok(bytes)
    }

    // The data file reaches stable storage first. After an interrupted rename
    // the caller can authenticate it and finish pinning the exact same bytes.
    fn commit(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() || bytes.len() > self.limit {
            return Err(invalid());
        }
        match self.read(false)? {
            Some(original) if original.as_slice() != bytes => {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            Some(_) => {}
            None => self
                .directory
                .write_atomic(&self.leaf, bytes, PublishMode::CreateNew)?,
        }
        if self
            .directory
            .read_optional(&self.pin, PIN_BYTES)?
            .is_none()
        {
            self.directory
                .write_atomic(&self.pin, &pin_digest(bytes), PublishMode::CreateNew)?;
        }
        // Reconcile an earlier rename with an uncertain durability result.
        self.directory.sync()?;
        if self
            .read(true)?
            .is_none_or(|original| original.as_slice() != bytes)
        {
            return Err(invalid());
        }
        Ok(())
    }
}

// Secret key files live under an independent, private owner. No registered
// key or dealer vault is exported until both role keys have durable pins.
// Record's lock and pin also protect the crash window between data and pin.
fn role_key(
    keys: &PrivateDirectory,
    round: &RoundV1,
    seat: u8,
    create: bool,
    role: &str,
) -> Result<MlKemKeyPair, StorageError> {
    let suite = super::KEM;
    let stem = role_name(&hex::encode(round.slot()), seat, role);
    let mut record = Record::acquire(keys, &stem, suite.secret_key_len(), !create)?;
    record.leaf = format!("{stem}.mlkem");
    let secret_key = match record.read(!create)? {
        Some(original) => original,
        None if create => {
            super::generate_keypair()
                .map_err(CeremonyError::from)?
                .secret_key
        }
        None => return Err(StorageError::Invalid),
    };
    let public_key = suite
        .public_key_from_secret_key(&secret_key)
        .map_err(|_| StorageError::Invalid)?
        .to_vec();
    suite
        .validate_key_pair(&public_key, &secret_key)
        .map_err(|_| StorageError::Invalid)?;
    if create {
        record.commit(&secret_key)?;
    }
    Ok(MlKemKeyPair {
        public_key,
        secret_key,
    })
}

pub(in crate::sumeragi::pq_beacon) fn restored_recipient(
    keys: &PrivateDirectory,
    round: &RoundV1,
    seat: u8,
) -> Result<MlKemKeyPair, StorageError> {
    role_key(keys, round, seat, false, "recipient")
}

pub(in crate::sumeragi::pq_beacon) fn role_keys(
    keys: &PrivateDirectory,
    round: &RoundV1,
    seat: u8,
    create: bool,
) -> Result<(MlKemKeyPair, MlKemKeyPair), StorageError> {
    let dealer = role_key(keys, round, seat, create, "dealer")?;
    let recipient = role_key(keys, round, seat, create, "recipient")?;
    if dealer.public_key() == recipient.public_key() {
        return Err(StorageError::Invalid);
    }
    Ok((dealer, recipient))
}

/// Remove every private record one seat kept for a finished round.
///
/// The caller holds the operator lock and has already made this round
/// unopenable. An interrupted removal is repeated with the same inputs. Secret
/// keys go first, so a partial result never keeps a key without its records.
///
/// # Errors
/// Refuses unsafe or replaced custody and reports every native removal failure.
pub(in crate::sumeragi::pq_beacon) fn erase(
    keys: &PrivateDirectory,
    records: &PrivateDirectory,
    slot: &Word,
    seat: u8,
    seats: u8,
) -> io::Result<()> {
    let encoded = hex::encode(slot);
    for role in ["dealer", "recipient"] {
        let stem = role_name(&encoded, seat, role);
        for suffix in ["mlkem", "sha384", "lock"] {
            remove_present(keys, &format!("{stem}.{suffix}"))?;
        }
    }
    keys.sync()?;
    remove_present(records, &registration_name(slot, seat))?;
    let stems =
        std::iter::once(record_name(&encoded, seat, None)).chain((0..seats).flat_map(|peer| {
            [
                sent_record_name(&encoded, seat, peer),
                record_name(&encoded, peer, Some(seat)),
            ]
        }));
    for stem in stems {
        for suffix in ["norito", "sha384", "lock"] {
            remove_present(records, &format!("{stem}.{suffix}"))?;
        }
    }
    records.sync()
}

/// Remove one entry of an exclusively owned directory if it is still there.
/// The caller completes the directory sync.
pub(in crate::sumeragi::pq_beacon) fn remove_present(
    directory: &PrivateDirectory,
    leaf: &str,
) -> io::Result<()> {
    match directory.custody_entry_kind(leaf) {
        Ok(CustodyEntryKind::File) => directory.remove_custody_file(leaf),
        Ok(CustodyEntryKind::Directory | CustodyEntryKind::Other) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconDealerVaultV1")]
#[norito(deny_unknown_fields)]
struct DealerVault {
    slot: Word,
    commitment: CommitmentV1,
    signature: Vec<u8>,
    public_key: Vec<u8>,
    envelopes: Vec<Vec<u8>>,
    seal: Vec<u8>,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconStoredDeliveryV1")]
#[norito(deny_unknown_fields)]
struct StoredDelivery {
    delivery: DeliveryV1,
    seal: Vec<u8>,
}

fn encode<T: norito::NoritoSerialize>(value: &T, limit: usize) -> io::Result<Vec<u8>> {
    let len = norito::canonical_frame_len(value).map_err(|_| invalid())?;
    if len == 0 || len > limit {
        return Err(invalid());
    }
    let bytes = norito::encode_canonical(value).map_err(|_| invalid())?;
    if bytes.len() != len {
        return Err(invalid());
    }
    Ok(bytes)
}

// The local envelope is never a network delivery, even for the dealer's
// own seat. The authenticated deal message binds slot, dealer and table.
fn local_binding(message: &Word, seat: u8, public_key: &[u8]) -> Word {
    Sha384::new()
        .chain_update(b"iroha:sumeragi-pq-beacon:local-row:v1\0")
        .chain_update(message)
        .chain_update([seat])
        .chain_update(public_key)
        .finalize()
        .into()
}

impl DealerVault {
    // The slot's committee fixes the envelope count. Every item in this
    // preimage has a fixed verified width, including the original signature.
    fn challenge(&self, message: &Word) -> Word {
        let mut digest = Sha384::new()
            .chain_update(b"iroha:sumeragi-pq-beacon:dealer-vault:v1\0")
            .chain_update(message)
            .chain_update(&self.signature)
            .chain_update(&self.public_key);
        for envelope in &self.envelopes {
            digest.update(envelope);
        }
        digest.finalize().into()
    }

    fn create(
        round: &RoundV1,
        signer: &KeyPair,
        dealer: u8,
        keys: &MlKemKeyPair,
    ) -> Result<Self, CeremonyError> {
        let (commitment, rows) = super::fresh_contribution(round, dealer)?;
        let message = round.deal_message(&commitment)?;
        let signature = super::sign(round, signer, dealer, &message)?;
        let public_key = keys.public_key();
        let mut envelopes = Vec::with_capacity(rows.len());
        for row in rows {
            let binding = local_binding(&message, row.seat, public_key);
            envelopes.push(transport::seal(public_key, &binding, &row)?);
        }
        let mut vault = Self {
            slot: *round.slot(),
            commitment,
            signature,
            public_key: public_key.to_vec(),
            envelopes,
            seal: Vec::new(),
        };
        vault.seal = super::sign(round, signer, dealer, &vault.challenge(&message))?;
        Ok(vault)
    }

    fn recover(
        bytes: &[u8],
        round: &RoundV1,
        dealer: u8,
        keys: &MlKemKeyPair,
    ) -> Result<Self, StorageError> {
        let limits =
            super::frame_limits(bytes, MAX_VAULT_BYTES).map_err(|_| StorageError::Invalid)?;
        let vault: Self = norito::decode_canonical_with_limits(bytes, limits)
            .map_err(|_| StorageError::Invalid)?;
        if &vault.slot != round.slot()
            || vault.commitment.dealer != dealer
            || vault.envelopes.len() != round.keys().len()
            || vault
                .envelopes
                .iter()
                .any(|row| row.len() != transport::ENVELOPE_BYTES)
        {
            return Err(StorageError::Invalid);
        }
        if vault.public_key.as_slice() != keys.public_key() {
            return Err(StorageError::Conflict);
        }
        round
            .verify_dealer(&vault.commitment, &vault.signature)
            .map_err(|_| StorageError::Invalid)?;
        let message = round
            .deal_message(&vault.commitment)
            .map_err(|_| StorageError::Invalid)?;
        round
            .verify_signature(dealer, &vault.challenge(&message), &vault.seal)
            .map_err(|_| StorageError::Invalid)?;
        Ok(vault)
    }

    // Decrypt one still-unserved seat. The private row drops before any
    // delivery can leave this function and never becomes a storage record.
    fn prepare(
        &self,
        round: &RoundV1,
        keys: &MlKemKeyPair,
        recipient: &RecipientV1,
    ) -> Result<DeliveryV1, CeremonyError> {
        let message = round.deal_message(&self.commitment)?;
        let binding = local_binding(&message, recipient.seat, keys.public_key());
        let envelope = self
            .envelopes
            .get(usize::from(recipient.seat))
            .ok_or(super::BeaconError::Shape)?;
        let row = transport::open(keys.secret_key(), &binding, envelope)?;
        round.check_row(&self.commitment, &row)?;
        super::seal_delivery(round, &self.commitment, &self.signature, recipient, &row)
    }
}

impl StoredDelivery {
    // The network signature authenticates a table. The local signature also
    // authenticates the exact recipient registration and randomized envelope.
    fn challenge(delivery: &DeliveryV1) -> io::Result<Word> {
        Ok(Sha384::new()
            .chain_update(b"iroha:sumeragi-pq-beacon:stored-delivery:v1\0")
            .chain_update(encode(delivery, MAX_DELIVERY_BYTES)?)
            .finalize()
            .into())
    }

    fn recover(
        bytes: &[u8],
        round: &RoundV1,
        vault: &DealerVault,
        seat: u8,
    ) -> Result<DeliveryV1, StorageError> {
        let limits =
            super::frame_limits(bytes, MAX_SENT_BYTES).map_err(|_| StorageError::Invalid)?;
        let stored: Self = norito::decode_canonical_with_limits(bytes, limits)
            .map_err(|_| StorageError::Invalid)?;
        let delivery = stored.delivery;
        if delivery.slot != vault.slot
            || delivery.commitment != vault.commitment
            || delivery.signature != vault.signature
            || delivery.recipient.seat != seat
            || delivery.recipient.public_key == vault.public_key
            || delivery.envelope.len() != transport::ENVELOPE_BYTES
        {
            return Err(StorageError::Invalid);
        }
        round
            .verify_signature(
                vault.commitment.dealer,
                &Self::challenge(&delivery)?,
                &stored.seal,
            )
            .map_err(|_| StorageError::Invalid)?;
        delivery.recipient.verify(round)?;
        Ok(delivery)
    }
}

/// Publish rows for any authenticated subset, returning deliveries in request
/// order. Retain the distinct dealer ML-KEM key independently for this slot.
/// Before first return, store the full original contribution encrypted under
/// that key. A late registration uses its own row of that same contribution.
/// Retrying a served seat returns the original ciphertext without resealing.
///
/// # Errors
/// Refuses competing writers, key changes, damaged originals, failed ceremony
/// checks or uncertain durability. A failed call can leave some pinned seats.
/// Retrying their original keys is safe. No error releases a delivery.
pub fn deal(
    directory: &PrivateDirectory,
    round: &RoundV1,
    signer: &KeyPair,
    dealer_keys: &MlKemKeyPair,
    recipients: &[RecipientV1],
) -> Result<Vec<DeliveryV1>, StorageError> {
    let dealer = super::seat(round, signer).map_err(CeremonyError::from)?;
    super::verify_recipients(round, recipients)?;
    super::KEM
        .validate_key_pair(dealer_keys.public_key(), dealer_keys.secret_key())
        .map_err(|_| CeremonyError::RecipientKey)?;
    if recipients
        .iter()
        .any(|recipient| recipient.public_key.as_slice() == dealer_keys.public_key())
    {
        return Err(StorageError::Conflict);
    }

    // The dealer lock stays live across preflight, creation and every seat.
    let root = Record::acquire(
        directory,
        &name(round, dealer, None),
        MAX_VAULT_BYTES,
        false,
    )?;
    let vault = if let Some(bytes) = root.read(false)? {
        let vault = DealerVault::recover(&bytes, round, dealer, dealer_keys)?;
        root.commit(&bytes)?;
        vault
    } else {
        // A surviving publication forbids a fresh draw even if both the
        // vault and its pin were lost. Never use its key to reserve a seat.
        for index in 0..round.keys().len() {
            let seat = u8::try_from(index).map_err(|_| StorageError::Invalid)?;
            let stem = sent_name(round, dealer, seat);
            if directory
                .read_optional(format!("{stem}.norito"), MAX_SENT_BYTES)?
                .is_some()
                || directory
                    .read_optional(format!("{stem}.sha384"), PIN_BYTES)?
                    .is_some()
            {
                return Err(StorageError::Invalid);
            }
        }
        let vault = DealerVault::create(round, signer, dealer, dealer_keys)?;
        root.commit(&encode(&vault, MAX_VAULT_BYTES)?)?;
        vault
    };

    // Check every requested seat before serving a new one. No search for
    // duplicate public keys in unrelated recipients' private records.
    let mut requests = Vec::with_capacity(recipients.len());
    for requested in recipients {
        let sent = Record::acquire(
            directory,
            &sent_name(round, dealer, requested.seat),
            MAX_SENT_BYTES,
            false,
        )?;
        let original = if let Some(bytes) = sent.read(false)? {
            let delivery = StoredDelivery::recover(&bytes, round, &vault, requested.seat)?;
            if delivery.recipient.public_key != requested.public_key {
                return Err(StorageError::Conflict);
            }
            sent.commit(&bytes)?;
            Some(delivery)
        } else {
            None
        };
        requests.push((sent, requested, original));
    }

    let mut deliveries = Vec::with_capacity(recipients.len());
    for (sent, requested, original) in requests {
        if let Some(delivery) = original {
            deliveries.push(delivery);
            continue;
        }
        let delivery = vault.prepare(round, dealer_keys, requested)?;
        let message = StoredDelivery::challenge(&delivery)?;
        let seal = super::sign(round, signer, dealer, &message)?;
        let stored = StoredDelivery { delivery, seal };
        sent.commit(&encode(&stored, MAX_SENT_BYTES)?)?;
        deliveries.push(stored.delivery);
    }
    directory.require_same_lock(&root.lock_name, &root.lock)?;
    Ok(deliveries)
}

/// Sign an availability receipt only after the encrypted row, its complete
/// signed table and the original public key handle have been durably retained.
///
/// # Errors
/// Refuses invalid deliveries, changed records, unavailable custody or signing failures.
pub fn receive(
    directory: &PrivateDirectory,
    round: &RoundV1,
    signer: &KeyPair,
    keys: &MlKemKeyPair,
    delivery: &DeliveryV1,
) -> Result<(CustodyV1, ReceiptV1), StorageError> {
    super::receive(round, signer, keys, delivery, |original| {
        let stem = name(
            round,
            original.commitment.dealer,
            Some(original.recipient.seat),
        );
        let record = Record::acquire(directory, &stem, MAX_DELIVERY_BYTES, false)?;
        record.commit(&encode(original, MAX_DELIVERY_BYTES)?)
    })
    .map_err(|error| match error {
        CeremonyError::Retention(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            StorageError::Conflict
        }
        CeremonyError::Retention(error) => StorageError::Io(error),
        other => StorageError::Ceremony(other),
    })
}

/// Restore only a previously published record for the local seat. The caller
/// supplies the independently retained ML-KEM key. This issues no new receipt.
///
/// # Errors
/// Rejects missing, altered, misaddressed or unverifiable original deliveries.
pub fn restore(
    directory: &PrivateDirectory,
    round: &RoundV1,
    signer: &KeyPair,
    keys: &MlKemKeyPair,
    dealer: u8,
) -> Result<CustodyV1, StorageError> {
    let seat = super::seat(round, signer).map_err(CeremonyError::from)?;
    let stem = name(round, dealer, Some(seat));
    let record = Record::acquire(directory, &stem, MAX_DELIVERY_BYTES, true)?;
    let bytes = record.read(true)?.ok_or(StorageError::Invalid)?;
    let delivery = DeliveryV1::decode(&bytes).map_err(|_| StorageError::Invalid)?;
    if delivery.commitment.dealer != dealer {
        return Err(StorageError::Invalid);
    }
    let custody = super::restore(round, signer, keys, &delivery)?;
    directory.sync()?;
    directory.require_same_lock(&record.lock_name, &record.lock)?;
    Ok(custody)
}

#[cfg(test)]
mod tests;
