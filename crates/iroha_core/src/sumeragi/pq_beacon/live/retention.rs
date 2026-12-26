//! Bounded retention of finished ceremony rounds.
//!
//! Every round adds two secret keys, a registration, a dealer vault and up to
//! two records per seat to private custody, and several public frames to the
//! input directory. Once State applies the round's boundary, peers and replay
//! read only the archived freeze and opening. This owner keeps the current
//! round and the finished round before it, and removes the rest.
//!
//! The ledger raises its floor before the first removal. A round at or below
//! the floor never opens again, so a removed record cannot be mistaken for an
//! absent first draw, even with an older State beside the same custody.
use super::*;
use ceremony::storage::{self, StorageError};
use iroha_data_model::sumeragi_finality::pq_beacon::Word;
use iroha_fs::PublishMode;

const LEDGER: &str = "rounds.norito";
const MAX_LEDGER_BYTES: usize = 64 * 1024;
const MAX_ROUNDS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconRetainedRoundV1")]
#[norito(deny_unknown_fields)]
struct Entry {
    boundary: u64,
    slot: Word,
    seat: u8,
    seats: u8,
}

#[derive(Debug, Default, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconRoundLedgerV1")]
#[norito(deny_unknown_fields)]
struct Ledger {
    /// Highest boundary whose private records may already be gone.
    retired_through: u64,
    /// Rounds whose records may still be present.
    rounds: Vec<Entry>,
}

impl Ledger {
    fn read(home: &PrivateDirectory) -> Result<Self, StorageError> {
        match home.read_optional(LEDGER, MAX_LEDGER_BYTES)? {
            Some(bytes) => decode(&bytes).ok_or(StorageError::Invalid),
            None => Ok(Self::default()),
        }
    }

    fn write(&self, home: &PrivateDirectory) -> Result<(), StorageError> {
        let bytes = norito::encode_canonical(self).map_err(|_| StorageError::Invalid)?;
        if bytes.len() > MAX_LEDGER_BYTES {
            return Err(StorageError::Invalid);
        }
        Ok(home.write_atomic(LEDGER, &bytes, PublishMode::Replace)?)
    }
}

/// List one round durably before its first private key or record exists.
///
/// # Errors
/// Refuses a retired round, a conflicting entry, damaged custody and native errors.
pub(super) fn enroll(
    home: &PrivateDirectory,
    round: &RoundV1,
    seat: u8,
) -> Result<(), StorageError> {
    let mut ledger = Ledger::read(home)?;
    if round.boundary() <= ledger.retired_through {
        return Err(StorageError::Retired);
    }
    let entry = Entry {
        boundary: round.boundary(),
        slot: *round.slot(),
        seat,
        seats: u8::try_from(round.keys().len()).map_err(|_| StorageError::Invalid)?,
    };
    if let Some(known) = ledger.rounds.iter().find(|known| known.slot == entry.slot) {
        if *known != entry {
            return Err(StorageError::Conflict);
        }
        // Reconcile an earlier publication with an uncertain durability result.
        return Ok(home.sync()?);
    }
    // A record that can never be removed must not stop a validator from taking
    // part. Forget the oldest retired entry and leave its files to the operator.
    while ledger.rounds.len() >= MAX_ROUNDS {
        let oldest = ledger
            .rounds
            .iter()
            .position(|known| known.boundary <= ledger.retired_through)
            .ok_or(StorageError::Invalid)?;
        ledger.rounds.remove(oldest);
    }
    ledger.rounds.push(entry);
    ledger.write(home)
}

/// Remove finished rounds older than the last one before `current`, which the
/// caller derived from the applied native tip.
///
/// # Errors
/// Reports the first failure after trying every retired round. A failed round
/// stays listed for the next call.
pub(super) fn retire(
    home: &PrivateDirectory,
    inbox: &Inbox,
    current: &RoundV1,
) -> Result<(), StorageError> {
    let mut ledger = Ledger::read(home)?;
    let last_finished = ledger
        .rounds
        .iter()
        .map(|entry| entry.boundary)
        .filter(|boundary| *boundary < current.boundary())
        .max();
    let floor = last_finished.and_then(|last| {
        ledger
            .rounds
            .iter()
            .map(|entry| entry.boundary)
            .filter(|boundary| *boundary < last)
            .max()
    });
    if let Some(floor) = floor
        && floor > ledger.retired_through
    {
        ledger.retired_through = floor;
        ledger.write(home)?;
    }
    let through = ledger.retired_through;
    let (retired, mut remaining): (Vec<_>, Vec<_>) = std::mem::take(&mut ledger.rounds)
        .into_iter()
        .partition(|entry| entry.boundary <= through);
    if retired.is_empty() {
        return Ok(());
    }
    let keys = home.open_child("keys")?;
    let records = home.open_child("deliveries")?;
    let mut result = Ok(());
    for entry in retired {
        let removed = storage::erase(&keys, &records, &entry.slot, entry.seat, entry.seats)
            .and_then(|()| inbox.retire(entry.boundary));
        if let Err(error) = removed {
            remaining.push(entry);
            if result.is_ok() {
                result = Err(error.into());
            }
        }
    }
    ledger.rounds = remaining;
    ledger.write(home)?;
    result
}

#[cfg(test)]
mod tests;
