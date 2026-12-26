//! Governed replacements for installed instruction and storage layouts.
//!
//! This is a read-only release candidate. It builds ordinary root-scoped change
//! sets and runs the native row programs without publishing definitions, granting
//! execution rights, or writing into State. The source remains authoritative
//! through the last copy stage. A stage returns one atomic set of mutations.
//!
//! TODO: Attach the typed State owners and the dispatcher to the release support
//! check together. Until then the candidate must fail local activation support.

use std::cmp::Ordering;

use iroha_data_model::NetworkId;
use iroha_data_model::runtime::obligation::{MigrationRecordV1, MigrationStatusV1};
use norito::{
    codec,
    core::{DecodeAttemptError, DecodeAttemptErrorKind, WireLayout, classify_decode_attempt},
};

mod definitions;
mod evidence;
mod tables;
pub use definitions::draft;

/// Refusals before a migration can emit any mutation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MigrationError {
    /// A local resource refusal is never grounds for invalidating a source row.
    #[error("migration preflight deferred by local resources: {0:?}")]
    Deferred(DecodeAttemptErrorKind),
    /// No program owns this namespace.
    #[error("no layout migration for the source namespace")]
    UnknownTable,
    /// The old bytes or their association with this key are invalid.
    #[error("invalid installed row")]
    InvalidSource,
    /// The new representation cannot be verified.
    #[error("invalid successor row")]
    InvalidTarget,
    /// A live obligation has no faithful representation in the new owner.
    #[error("the installed obligation must finish under its selected owner")]
    DrainRequired,
    /// The cursor or the supplied sequence is invalid.
    #[error("source keys must strictly advance in typed storage order")]
    InvalidOrder,
    /// The operation does not apply in this phase.
    #[error("invalid migration phase")]
    WrongPhase,
    /// A stage would exceed its descriptor.
    #[error("migration stage exceeds the declared effect bound")]
    StageLimit,
}

// These are preflight diagnostics only. Keep allocation and outer budget
// refusals separate from a malformed authenticated leaf.
fn classify(error: DecodeAttemptError, invalid: MigrationError) -> MigrationError {
    if error.refused_by_enclosing_layer() {
        return MigrationError::Deferred(DecodeAttemptErrorKind::EnclosingLimit);
    }
    match error.kind() {
        DecodeAttemptErrorKind::Invalid => invalid,
        local => MigrationError::Deferred(local),
    }
}

fn copy_leaf(bytes: &[u8]) -> Result<Vec<u8>, MigrationError> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len())
        .map_err(|_| MigrationError::Deferred(DecodeAttemptErrorKind::Allocator))?;
    copy.extend_from_slice(bytes);
    Ok(copy)
}

fn leaf<T: codec::Decode>(bytes: &[u8], invalid: MigrationError) -> Result<T, MigrationError> {
    classify_decode_attempt(|| {
        let decoded = codec::decode_bare_with_layout(bytes, WireLayout::Compact)?;
        codec::verify_exact_payload_with_layout(&decoded, bytes, WireLayout::Compact)?;
        Ok(decoded)
    })
    .map_err(|error| classify(error, invalid))
}

fn source<T: codec::Decode>(bytes: &[u8]) -> Result<T, MigrationError> {
    leaf(bytes, MigrationError::InvalidSource)
}

fn target<T: codec::Decode>(bytes: &[u8]) -> Result<T, MigrationError> {
    leaf(bytes, MigrationError::InvalidTarget)
}

/// A complete canonical key and value from the source storage owner.
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    /// Bare compact V1 key leaf.
    pub key: &'a [u8],
    /// Bare compact V1 value leaf (the owned semantic projection for a trigger).
    pub value: &'a [u8],
}

/// A mutation of a single key. A delete is distinct from an empty value.
#[derive(Debug, PartialEq, Eq)]
pub struct Mutation {
    /// The exact selected namespace to write.
    pub namespace: &'static str,
    /// A validated, byte-preserving canonical key.
    pub key: Vec<u8>,
    /// A bare compact successor leaf, or deletion.
    pub value: Option<Vec<u8>>,
}

/// A complete bounded copy or drain step. The input must be a contiguous
/// slice from the owner's ordered seek, including one lookahead if present.
#[derive(Debug, PartialEq, Eq)]
pub struct Stage {
    /// Apply these effects and the cursor as one transaction.
    pub effects: Vec<Mutation>,
    /// Last copied key. Draining always starts at the least remaining key.
    pub cursor: Vec<u8>,
    /// Whether the owner's scan exhausted this table.
    pub exhausted: bool,
}

// Same per-program bound as the stock replay migration. No unbounded scan.
const ROWS_PER_STAGE: u32 = 2;

fn table(namespace: &str) -> Result<&'static tables::Table, MigrationError> {
    tables::TABLES
        .iter()
        .find(|table| table.source == namespace)
        .ok_or(MigrationError::UnknownTable)
}

/// Use the authenticated source root’s network ID for both copy and mirror.
/// Execute the program for one source table, returning no partial writes on
/// failure. Copy seeks strictly beyond the committed cursor. Drain starts at
/// the beginning, and is legal only after the governed cutover.
///
/// # Errors
/// Rejects malformed leaves, out-of-order keys, excess input and live obligations.
pub fn stage(
    network: &NetworkId,
    namespace: &str,
    record: &MigrationRecordV1,
    rows: &[Row<'_>],
) -> Result<Stage, MigrationError> {
    let table = table(namespace)?;
    let drain = match record.status {
        MigrationStatusV1::Running => false,
        MigrationStatusV1::CutOver(_) => true,
        _ => return Err(MigrationError::WrongPhase),
    };
    let limit = ROWS_PER_STAGE as usize;
    if rows.len() > limit + 1 {
        return Err(MigrationError::StageLimit);
    }
    let mut previous = if drain {
        &[][..]
    } else {
        record.cursor.as_slice()
    };
    if !previous.is_empty() {
        evidence::validate_key(namespace, previous)?;
        (table.compare)(previous, previous)?;
    }
    let mut effects = Vec::with_capacity(rows.len().min(limit));
    for (index, row) in rows.iter().enumerate() {
        evidence::validate_key(namespace, row.key)?;
        if !previous.is_empty() && (table.compare)(previous, row.key)? != Ordering::Less {
            return Err(MigrationError::InvalidOrder);
        }
        if index == limit {
            break;
        }
        let (namespace, value) = if drain {
            (table.compare)(row.key, row.key)?;
            (table.source, None)
        } else {
            (
                table.destination,
                Some((table.transform)(
                    network,
                    table.source,
                    row.key,
                    row.value,
                )?),
            )
        };
        effects.push(Mutation {
            namespace,
            key: copy_leaf(row.key)?,
            value,
        });
        previous = row.key;
    }
    Ok(Stage {
        effects,
        cursor: if drain {
            copy_leaf(&record.cursor)?
        } else {
            copy_leaf(previous)?
        },
        exhausted: rows.len() <= limit,
    })
}

/// Mirror an upsert or deletion from the installed owner. While a stage is
/// suspended or faulted the already copied prefix must still be mirrored.
/// After cutover an old-owner write is a fault, never a shadow write.
///
/// # Errors
/// Rejects stale writes, malformed keys and nonrepresentable rows.
pub fn barrier(
    network: &NetworkId,
    namespace: &str,
    record: &MigrationRecordV1,
    key: &[u8],
    value: Option<&[u8]>,
) -> Result<Option<Mutation>, MigrationError> {
    let table = table(namespace)?;
    if !record.barrier_holds() {
        return Err(MigrationError::WrongPhase);
    }
    evidence::validate_key(namespace, key)?;
    if !record.staged() && !record.cursor.is_empty() {
        evidence::validate_key(namespace, &record.cursor)?;
    }
    (table.compare)(key, key)?;
    if !record.staged()
        && (record.cursor.is_empty() || (table.compare)(key, &record.cursor)? == Ordering::Greater)
    {
        return Ok(None);
    }
    Ok(Some(Mutation {
        namespace: table.destination,
        key: copy_leaf(key)?,
        value: value
            .map(|v| (table.transform)(network, table.source, key, v))
            .transpose()?,
    }))
}

#[cfg(test)]
pub(crate) fn schema_pairs() -> impl Iterator<
    Item = (
        &'static str,
        &'static str,
        &'static str,
        bool,
        iroha_schema::MetaMap,
        iroha_schema::MetaMap,
    ),
> {
    tables::TABLES.iter().flat_map(|table| {
        [
            ("key", table.key_changed, table.key),
            ("value", table.value_changed, table.value),
        ]
        .into_iter()
        .map(move |(position, changed, codec)| {
            let (source, target) = codec();
            (
                table.source,
                table.destination,
                position,
                changed,
                source,
                target,
            )
        })
    })
}

#[cfg(test)]
mod tests;
