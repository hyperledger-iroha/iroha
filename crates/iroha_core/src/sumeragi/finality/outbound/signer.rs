//! The BLS key of one seat and its durable signing record.
//!
//! [`enroll`] makes the private folder of a seat once, before its network exists. A validator
//! resumes only with that folder. Back up the key file alone, never the record, and never let
//! two nodes use one folder or copies of it.
//!
//! The record binds the key to its validator and, from the first start, to its network. Before a
//! share exists, its height and digest are in the record (R3). They stay there until the height
//! has its certificate, so that a restarted node signs exactly the same values again.

use std::{fs::File, io, path::Path, sync::Mutex};

use iroha_crypto::{
    Algorithm, ExposedPrivateKey, KeyPair, PrivateKey, PublicKey, bls::consensus::sign_preimage,
};
use iroha_data_model::NetworkId;
use iroha_fs::{PrivateDirectory, PublishMode};
use zeroize::Zeroizing;

use super::{KEY_LEN, MAX_BATCH, OutboundBlockV1, OutboundErrorV1, OutboundShareV1, Result};

/// The private BLS key of the seat as a canonical multihash: the one file to back up.
pub const KEY_FILE: &str = "outbound.key";
const OWNER: &str = "outbound.lock";
const RECORD: &str = "outbound-record.norito";
const MAX_KEY_BYTES: usize = 256;
// Up to MAX_OPEN statements, two public keys and a network.
const MAX_RECORD_BYTES: usize = 256 * 1024;
/// Signed heights that may wait for their certificate. Signing then pauses and loses nothing:
/// the later heights are signed from history.
pub const MAX_OPEN: usize = 1_024;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core::sumeragi::finality::outbound::StatementV1")]
struct StatementV1 {
    height: u64,
    digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::sumeragi::finality::outbound::RecordV1")]
struct RecordV1 {
    /// Empty until the first start of the network.
    network: Option<NetworkId>,
    validator: PublicKey,
    key: PublicKey,
    /// Highest height ever signed; zero before the first.
    last: u64,
    /// Signed heights without a certificate, ascending and at most `last`.
    open: Vec<StatementV1>,
}

impl RecordV1 {
    fn read(directory: &PrivateDirectory) -> Result<Self> {
        let bytes = directory.read(RECORD, MAX_RECORD_BYTES)?;
        let record: Self = norito::decode_canonical(&bytes).map_err(|_| OutboundErrorV1::Record)?;
        let ordered = record
            .open
            .is_sorted_by(|left, right| left.height < right.height);
        let bounded = record
            .open
            .last()
            .is_none_or(|statement| statement.height <= record.last);
        if !ordered || !bounded || record.open.len() > MAX_OPEN {
            return Err(OutboundErrorV1::Record);
        }
        Ok(record)
    }

    fn persist(&self, directory: &PrivateDirectory, mode: PublishMode) -> Result<()> {
        let bytes = norito::encode_canonical(self).map_err(|_| OutboundErrorV1::Record)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(OutboundErrorV1::Record);
        }
        directory.write_atomic(RECORD, &bytes, mode)?;
        Ok(())
    }

    // R3. A height in `open` admits only its own digest. Any other height must be above every
    // height signed before. One durable write covers the whole batch.
    fn reserve(
        &mut self,
        directory: &PrivateDirectory,
        certified: &dyn Fn(u64) -> Result<bool>,
        statements: &[StatementV1],
    ) -> Result<()> {
        let mut next = self.clone();
        let mut open = Vec::with_capacity(next.open.len());
        for statement in &next.open {
            if !certified(statement.height)? {
                open.push(*statement);
            }
        }
        next.open = open;
        for statement in statements {
            if cfg!(all(test, sumeragi_core_mutation = "HC1156")) {
                continue;
            }
            let recorded = self
                .open
                .iter()
                .find(|recorded| recorded.height == statement.height);
            match recorded {
                Some(recorded) if recorded == statement => {}
                None if statement.height > next.last => {
                    next.last = statement.height;
                    next.open.push(*statement);
                }
                _ => return Err(OutboundErrorV1::Conflict(statement.height)),
            }
        }
        if next.open.len() > MAX_OPEN {
            return Err(OutboundErrorV1::Backlog);
        }
        if next != *self {
            next.persist(directory, PublishMode::Replace)?;
            *self = next;
        }
        Ok(())
    }
}

/// Make the private folder of one seat: its BLS key and an empty signing record.
///
/// Call it once per seat, before the genesis that binds the key is signed. The first start of
/// the validator binds the record to its network.
///
/// # Errors
/// Refuses a validator without an ML-DSA-65 key, a key that is not BLS, a folder that already
/// holds any of the seat's files, and storage failures.
pub fn enroll(path: &Path, validator: &PublicKey, key_pair: &KeyPair) -> Result<()> {
    if validator.try_algorithm().ok() != Some(Algorithm::MlDsa)
        || key_pair.algorithm() != Algorithm::BlsNormal
    {
        return Err(OutboundErrorV1::Identity);
    }
    let text = Zeroizing::new(
        ExposedPrivateKey(key_pair.private_key().clone())
            .try_to_multihash_string()
            .map_err(|_| OutboundErrorV1::Identity)?,
    );
    let directory = PrivateDirectory::open_or_create(path)?;
    let owner = directory.create_lock(OWNER)?;
    owner.try_lock().map_err(io::Error::from)?;
    directory.write_atomic(KEY_FILE, text.as_bytes(), PublishMode::CreateNew)?;
    RecordV1 {
        network: None,
        validator: validator.clone(),
        key: key_pair.public_key().clone(),
        last: 0,
        open: Vec::new(),
    }
    .persist(&directory, PublishMode::CreateNew)?;
    directory.sync()?;
    directory.require_same_lock(OWNER, &owner)?;
    Ok(())
}

/// The folder of one seat, held against any other writer.
struct Folder {
    directory: PrivateDirectory,
    owner: File,
    record: RecordV1,
    private_key: PrivateKey,
    key: [u8; KEY_LEN],
}

impl Folder {
    fn take(path: &Path, validator: &PublicKey) -> Result<Self> {
        let directory = PrivateDirectory::open(path)?;
        let owner = directory.open_existing_lock(OWNER)?;
        owner.try_lock().map_err(io::Error::from)?;
        directory.require_same_lock(OWNER, &owner)?;
        let text = directory.read(KEY_FILE, MAX_KEY_BYTES)?;
        let private_key: PrivateKey = core::str::from_utf8(&text)
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or(OutboundErrorV1::Identity)?;
        let public_key = PublicKey::from_private_key(&private_key)?;
        let record = RecordV1::read(&directory)?;
        if record.validator != *validator || record.key != public_key {
            return Err(OutboundErrorV1::Identity);
        }
        let key = match public_key.try_to_bytes() {
            Ok((Algorithm::BlsNormal, bytes)) => {
                <[u8; KEY_LEN]>::try_from(bytes).map_err(|_| OutboundErrorV1::Identity)?
            }
            _ => return Err(OutboundErrorV1::Identity),
        };
        Ok(Self {
            directory,
            owner,
            record,
            private_key,
            key,
        })
    }
}

/// The BLS key that [`enroll`] left in the folder of `validator`, for the author of a genesis.
///
/// A node starts even if its folder does not fit the signed seat table, and then signs nothing.
/// So whoever signs the table compares each row with the folder first. This call binds the
/// folder to no network.
///
/// # Errors
/// Refuses a folder that another network has used, and what [`OutboundSignerV1::open`] refuses.
pub fn enrolled_key(path: &Path, validator: &PublicKey) -> Result<[u8; KEY_LEN]> {
    let folder = Folder::take(path, validator)?;
    if folder.record.network.is_some() {
        return Err(OutboundErrorV1::Network);
    }
    Ok(folder.key)
}

/// Exclusive signer of one seat's outbound shares.
///
/// It signs [`OutboundBlockV1`] values only, so no caller can make the key sign other bytes.
pub struct OutboundSignerV1 {
    directory: PrivateDirectory,
    owner: File,
    record: Mutex<RecordV1>,
    private_key: PrivateKey,
    key: [u8; KEY_LEN],
}

impl OutboundSignerV1 {
    /// Resume with the folder that [`enroll`] made for `validator`.
    ///
    /// The first call binds the record to `network`. Nothing missing is ever made again.
    ///
    /// # Errors
    /// Refuses a missing, damaged or foreign folder, another writer and storage failures.
    pub fn open(path: &Path, network: NetworkId, validator: &PublicKey) -> Result<Self> {
        let Folder {
            directory,
            owner,
            mut record,
            private_key,
            key,
        } = Folder::take(path, validator)?;
        match record.network {
            Some(bound) if bound != network => return Err(OutboundErrorV1::Network),
            Some(_) => {}
            None => {
                record.network = Some(network);
                record.persist(&directory, PublishMode::Replace)?;
            }
        }
        // A rename may have completed just before an earlier process stopped.
        directory.sync()?;
        directory.require_same_lock(OWNER, &owner)?;
        Ok(Self {
            directory,
            owner,
            record: Mutex::new(record),
            private_key,
            key,
        })
    }

    /// The BLS key of the seat, for the comparison with the signed seat table.
    #[must_use]
    pub const fn key(&self) -> &[u8; KEY_LEN] {
        &self.key
    }

    /// The highest height that this key has signed; zero before the first.
    ///
    /// # Errors
    /// An earlier signing call panicked.
    pub fn last(&self) -> Result<u64> {
        Ok(self
            .record
            .lock()
            .map_err(|_| OutboundErrorV1::Record)?
            .last)
    }

    /// Whether the record lets this key sign `height`: it is above every signed height, or its
    /// recorded value still waits for a certificate.
    ///
    /// # Errors
    /// An earlier signing call panicked.
    pub fn admits(&self, height: u64) -> Result<bool> {
        let record = self.record.lock().map_err(|_| OutboundErrorV1::Record)?;
        Ok(height > record.last
            || record
                .open
                .iter()
                .any(|statement| statement.height == height))
    }

    /// Signed heights that had no certificate at the last call of [`Self::sign`], lowest first.
    ///
    /// # Errors
    /// An earlier signing call panicked.
    pub fn open_heights(&self) -> Result<Vec<u64>> {
        Ok(self
            .record
            .lock()
            .map_err(|_| OutboundErrorV1::Record)?
            .open
            .iter()
            .map(|statement| statement.height)
            .collect())
    }

    /// Sign up to [`MAX_BATCH`] final blocks in ascending order.
    ///
    /// `certified` tells whether a height has its stored certificate: the record forgets the
    /// digest of such a height. The digests of the batch are durable before the first signature
    /// exists; after an interruption the same call gives the same shares.
    ///
    /// # Errors
    /// Refuses a block whose generation does not hold this key, another value for a signed
    /// height, a height below the highest signed one, a full record and storage failures. No
    /// share of the batch is returned on any error.
    pub fn sign(
        &self,
        certified: &dyn Fn(u64) -> Result<bool>,
        blocks: &[&OutboundBlockV1],
    ) -> Result<Vec<OutboundShareV1>> {
        if blocks.len() > MAX_BATCH {
            return Err(OutboundErrorV1::Source("too many blocks in one batch"));
        }
        let mut shares = Vec::with_capacity(blocks.len());
        for block in blocks {
            let position = block
                .keys()
                .iter()
                .position(|key| *key == self.key)
                .and_then(|position| u8::try_from(position).ok())
                .ok_or(OutboundErrorV1::Identity)?;
            shares.push(OutboundShareV1 {
                height: block.height(),
                position,
                digest: block.digest(),
                signature: [0; super::SIGNATURE_LEN],
            });
        }
        let statements: Vec<_> = shares
            .iter()
            .map(|share| StatementV1 {
                height: share.height,
                digest: share.digest,
            })
            .collect();
        // The check, the durable record and the signatures are one local operation.
        let mut record = self.record.lock().map_err(|_| OutboundErrorV1::Record)?;
        self.recheck(&record)?;
        record.reserve(&self.directory, certified, &statements)?;
        self.recheck(&record)?;
        for (share, block) in shares.iter_mut().zip(blocks) {
            share.signature = sign_preimage(&self.private_key, &block.preimage())?;
            if !block.accepts(share) {
                return Err(OutboundErrorV1::Identity);
            }
        }
        self.directory.require_same_lock(OWNER, &self.owner)?;
        Ok(shares)
    }

    fn recheck(&self, record: &RecordV1) -> Result<()> {
        self.directory.require_same_lock(OWNER, &self.owner)?;
        if RecordV1::read(&self.directory)? != *record {
            return Err(OutboundErrorV1::Record);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
